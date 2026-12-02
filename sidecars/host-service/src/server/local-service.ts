import { Hono } from "hono";
import { createTwitchRuntime } from "./twitch-runtime";
import type { TwitchRuntime } from "./twitch-runtime";
import { createLedgerApi } from "../api/ledger-api";
import { createFrankfurterFxSource } from "../adapters/fx/frankfurter-fx";
import { createLocalLedger } from "../storage/local-ledger";
import { LocalAccess } from "./local-access";
import { discoverTailnetNetwork } from "./tailnet-network";
import { createRainbetGameCatalogSource } from "../adapters/catalog/rainbet-game-catalog";
import { createHuntOverlayCredentials } from "../adapters/overlays/hunt-overlay-credentials";
import { createHuntOverlayPublicApi } from "../api/overlays/hunt-overlay-public-api";
import type { HuntOverlayRuntime } from "../api/overlays/hunt-overlay-api";
import { createHuntOverlayAssets } from "./hunt-overlay-assets";
import { validateTwitchOrigin } from "./twitch-settings";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import type { ServiceLayout } from "./service-layout";
import type { ServiceSettings } from "./service-settings";
import { createStandaloneHost } from "./standalone-host";
import type { ServiceMode, StandaloneHost } from "./standalone-host";
import { createOwnerSignIn } from "./owner-sign-in";
import type { HostSignIn } from "@ghost-stream/domain/host/host-sign-in.ts";
import type { HostOwnerToken } from "@ghost-stream/domain/host/host-owner-token.ts";
import type { HostChannelRoles } from "@ghost-stream/domain/host/host-channel-roles.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { createHostPairing } from "@ghost-stream/domain/host/host-pairing.ts";
import { createTwitchIdentitySource } from "../adapters/twitch/auth/twitch-identity";
import { createRemoteApp, memberActorResolver } from "./remote-listener";
import { createHostRemote } from "@ghost-stream/domain/host/host-remote.ts";
import { createOpenTunnel } from "../adapters/tunnel/opentunnel";
import { createHostEvents } from "@ghost-stream/domain/host/host-events.ts";
import { createHostEventSources, PublishingStores } from "./host-event-sources";
import { createOwnerTwitchRuntime } from "./owner-twitch-runtime";
import type { OwnerEventSub } from "./owner-eventsub";
import type { WorkspaceJoin } from "@ghost-stream/domain/host/host-workspaces.ts";
import type { OwnerOverview } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import { createObsRuntime } from "./obs-runtime";
import type { OwnerStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { OwnerStreamLive } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import type { TwitchStreamSessionLog } from "@ghost-stream/domain/twitch/stream/twitch-stream-session.ts";
import type { OwnerWhispers } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";

const now = () => new Date();

/**
 * Composes storage, the Twitch runtime and the API/OBS listeners for one service process, and stops them in
 * order on SIGINT/SIGTERM. `bun run start` uses the checkout layout and access; the compiled service uses embedded
 * resources and standalone owner access.
 */
export async function startLocalService(
  layout: ServiceLayout,
  settings: ServiceSettings,
  mode: ServiceMode,
): Promise<void> {
  if (mode.kind === "standalone" && settings.server.TAILNET_ACCESS === "true")
    throw new Error(
      "The standalone service accepts only loopback owner access. Unset TAILNET_ACCESS, then restart.",
    );
  const tailnet = await discoverTailnetNetwork(settings.server.TAILNET_ACCESS === "true");
  const twitchOrigin = validateTwitchOrigin(settings.twitch, tailnet, [
    settings.server.PORT,
    settings.server.VITE_PORT,
  ]);
  if (!twitchOrigin.ok) throw new Error(twitchOrigin.error.message);
  let overlay: HuntOverlayRuntime | null = null;
  if (settings.server.overlay.kind === "enabled") {
    const credentials = await createHuntOverlayCredentials(settings.server.overlay.key);
    if (!credentials.ok) throw new Error(credentials.error.message);
    overlay = {
      credentials: credentials.value,
      publicOrigin: settings.server.overlay.publicOrigin,
    };
  }
  const database = createLocalLedger(settings.server.DB_PATH, { migrations: layout.migrations });
  const catalog = createGameCatalogService(
    database.ledger.catalog,
    createRainbetGameCatalogSource(fetch),
    now,
  );
  const roster = HostRoster.fromStores(database.hostOwner, database.hostMembers);
  let ownerSignIn: HostSignIn | null = null;
  let workspaceJoin: WorkspaceJoin | null = null;
  let ownerOverview: OwnerOverview | null = null;
  let ownerStream: OwnerStream | null = null;
  let ownerStreamLive: OwnerStreamLive | null = null;
  let ownerWhispers: OwnerWhispers | null = null;
  let ownerTwitch: {
    readonly token: HostOwnerToken;
    readonly roles: HostChannelRoles;
    readonly eventSub: OwnerEventSub;
    readonly streamSession: TwitchStreamSessionLog;
  } | null = null;
  if (settings.ownerSignIn) {
    const created = await createOwnerSignIn({
      clientId: settings.ownerSignIn.clientId,
      hostOwner: database.hostOwner,
      hostWorkspaces: database.hostWorkspaces,
      now,
    });
    if (!created.ok) {
      database.close();
      throw new Error(created.error.message);
    }
    ownerSignIn = created.value.signIn;
    workspaceJoin = mode.kind === "standalone" ? created.value.join : null;
    ownerOverview = mode.kind === "standalone" ? created.value.overview : null;
    ownerStream = mode.kind === "standalone" ? created.value.stream : null;
    ownerStreamLive = mode.kind === "standalone" ? created.value.streamLive : null;
    ownerWhispers = mode.kind === "standalone" ? created.value.whispers : null;
    ownerTwitch = {
      token: created.value.token,
      roles: created.value.roles,
      eventSub: created.value.eventSub,
      streamSession: created.value.stream.session,
    };
  }
  if (mode.kind === "standalone" && settings.twitch) {
    database.close();
    throw new Error(
      "The standalone service runs Twitch tools on the owner's sign-in; the legacy TWITCH_CLIENT_ID/TWITCH_CLIENT_SECRET settings are for checkout runs only. Unset them (or TWITCH_SETTINGS_FILE), then restart.",
    );
  }
  // OBS on this computer is an owner tool of the standalone app; checkout runs leave it off.
  const obs = mode.kind === "standalone" ? createObsRuntime(database.obsConnection) : null;
  const ownerTwitchRuntime =
    mode.kind === "standalone" && ownerTwitch && settings.ownerSignIn
      ? await createOwnerTwitchRuntime({
          clientId: settings.ownerSignIn.clientId,
          token: ownerTwitch.token,
          roles: ownerTwitch.roles,
          eventSub: ownerTwitch.eventSub,
          streamSession: ownerTwitch.streamSession,
          roster,
          hostOwner: database.hostOwner,
          hostMembers: database.hostMembers,
          giveawayStore: database.giveaways,
          callStore: database.calls,
          catalogStore: database.ledger.catalog,
          catalog,
          hostWorkspaces: database.hostWorkspaces,
          chatWorkspaceStore: database.chatWorkspace,
          chatLogStore: database.chatLogs,
          now,
        })
      : null;
  // Signing out stops everything that used the owner's token before Twitch revokes it; signing in again resumes it.
  ownerSignIn?.onSignedOut(async (owner) => {
    ownerTwitchRuntime?.signedOut(owner.userId);
    await Promise.all([ownerStreamLive?.signedOut(), ownerWhispers?.signedOut()]);
  });
  ownerSignIn?.onSignedIn(async () => {
    await Promise.all([ownerTwitchRuntime?.signedIn(), ownerWhispers?.start()]);
  });
  let twitch: TwitchRuntime | null = null;
  if (settings.twitch && twitchOrigin.value) {
    const initialized = await createTwitchRuntime({
      settings: settings.twitch,
      origin: twitchOrigin.value,
      roster,
      authStore: database.twitch,
      catalogStore: database.ledger.catalog,
      callStore: database.calls,
      giveawayStore: database.giveaways,
      chatWorkspaceStore: database.chatWorkspace,
      chatLogStore: database.chatLogs,
      catalog,
      now,
    });
    if (!initialized.ok) {
      database.close();
      throw new Error(initialized.error.message);
    }
    twitch = initialized.value;
  }
  const host: StandaloneHost | null =
    mode.kind === "standalone"
      ? createStandaloneHost({
          mode,
          port: settings.server.PORT,
          now,
          // Declared below; only called once the listeners are running.
          shutdown: () => shutdownLocalServer(),
          twitchClientId: settings.ownerSignIn?.clientId ?? null,
        })
      : null;
  // Pairing verifies invitees with the same public Twitch client; without it there is no remote listener.
  const pairing =
    mode.kind === "standalone" && settings.ownerSignIn
      ? createHostPairing({
          store: database.hostPairing,
          members: database.hostMembers,
          owner: database.hostOwner,
          proof: createTwitchIdentitySource(fetch, settings.ownerSignIn.clientId),
          now,
        })
      : null;
  const access = LocalAccess.policy(
    [settings.server.PORT, settings.server.VITE_PORT],
    tailnet,
    twitchOrigin.value,
  );
  const resolveActor =
    host?.resolveActor ?? (async (request: Request) => LocalAccess.resolve(request, access));
  const remote =
    pairing && mode.kind === "standalone"
      ? createHostRemote({
          store: database.hostRemote,
          tunnel: createOpenTunnel(`127.0.0.1:${mode.remotePort}`),
          now,
          schedule: (run, ms) => {
            const timer = setTimeout(run, ms);
            return () => clearTimeout(timer);
          },
        })
      : null;
  // Every writer goes through publishing stores, so event streams on both listeners see each change.
  const hub = createHostEvents();
  const ledger = {
    ...database.ledger,
    hunts: PublishingStores.hunts(database.ledger.hunts, hub),
    overlays: PublishingStores.overlays(database.ledger.overlays, hub),
  };
  const shared = {
    ledger,
    fx: database.fx,
    fxSource: createFrankfurterFxSource(fetch, now),
    now,
    catalog,
    overlay,
    members: PublishingStores.members(database.hostMembers, hub),
    pairing,
    events: {
      hub,
      sources: createHostEventSources(ledger, { runtime: ownerTwitchRuntime, roster }),
    },
    ownerTwitch: ownerTwitchRuntime,
    inviteUrl: (code: string) => remote?.inviteUrl(code) ?? null,
  };
  const ledgerApi = createLedgerApi({
    ...shared,
    resolveActor,
    twitch: twitch?.api ?? null,
    ownerSignIn,
    remote,
    preferences: database.hostPreferences,
    workspaces: workspaceJoin,
    overview: ownerOverview,
    obs,
    stream: ownerStream,
    streamLive: ownerStreamLive,
    whispers: ownerWhispers,
  });
  // Members reach Twitch through their own service; the host serves them shared state only.
  const remoteApp = pairing
    ? createRemoteApp(
        pairing,
        createLedgerApi({ ...shared, resolveActor: memberActorResolver(pairing) }),
      )
    : null;
  // Host routes come first: the ledger API answers every other /api/* path itself.
  const app = new Hono();
  if (host) app.route("/", host.routes);
  app.route("/", ledgerApi);

  function listenLedger(hostname: string) {
    return Bun.serve({
      hostname,
      port: settings.server.PORT,
      maxRequestBodySize: 21 * 1024 * 1024,
      idleTimeout: 60,
      fetch: app.fetch,
    });
  }

  const servers = [listenLedger("127.0.0.1")];
  if (overlay && settings.server.overlay.kind === "enabled") {
    const source = createHuntOverlayPublicApi(database.ledger.overlays, overlay.credentials);
    source.route("/", createHuntOverlayAssets(layout.overlayAssets));
    try {
      servers.push(
        Bun.serve({
          hostname: "127.0.0.1",
          port: settings.server.overlay.port,
          maxRequestBodySize: 8192,
          fetch: source.fetch,
        }),
      );
    } catch (cause) {
      await Promise.all(servers.map((server) => server.stop(true)));
      await twitch?.close();
      await ownerTwitchRuntime?.close();
      obs?.close();
      database.close();
      throw new Error(
        "Could not start the overlay listener. Check HUNT_OVERLAY_PORT for an existing listener, then restart.",
        { cause },
      );
    }
    console.log(`Bonus hunt source available at ${overlay.publicOrigin}/hunt`);
  }
  if (remoteApp && mode.kind === "standalone") {
    try {
      servers.push(
        Bun.serve({
          hostname: "127.0.0.1",
          port: mode.remotePort,
          maxRequestBodySize: 21 * 1024 * 1024,
          idleTimeout: 60,
          fetch: remoteApp.fetch,
        }),
      );
    } catch (cause) {
      await Promise.all(servers.map((server) => server.stop(true)));
      await twitch?.close();
      await ownerTwitchRuntime?.close();
      obs?.close();
      database.close();
      throw new Error(
        `Could not start the remote listener on 127.0.0.1:${mode.remotePort}. Free the port or set GHOST_STREAM_REMOTE_PORT, then restart.`,
        { cause },
      );
    }
    console.log(`Remote listener (tunnel target only): http://127.0.0.1:${mode.remotePort}`);
    void remote?.resume().then((resumed) => {
      if (!resumed.ok) console.warn(resumed.error.message);
    });
  }
  if (tailnet.kind === "connected") {
    try {
      servers.push(listenLedger(tailnet.ipv4));
    } catch (cause) {
      await Promise.all(servers.map((server) => server.stop(true)));
      await twitch?.close();
      await ownerTwitchRuntime?.close();
      obs?.close();
      database.close();
      throw new Error(
        "Could not bind the ledger to its Tailscale address. Check Tailscale and PORT, then restart.",
        { cause },
      );
    }
    console.log(`Phone / tailnet: http://${tailnet.ipv4}:${settings.server.PORT}`);
  } else if (tailnet.kind === "unavailable") {
    console.warn(tailnet.reason);
  }
  console.log(`Rainbet Ledger running at http://127.0.0.1:${settings.server.PORT}`);
  if (host) {
    const link = await host.register();
    if (!link.ok) {
      await Promise.all([
        ...servers.map((server) => server.stop(true)),
        twitch?.close(),
        ownerTwitchRuntime?.close(),
      ]);
      obs?.close();
      database.close();
      throw new Error(link.error.message);
    }
  }

  twitch?.startMaintenance();
  // Whispers arrive whether or not a window is open; an owner not yet signed in is checked again on the next read.
  void ownerWhispers?.start();
  const obsStarted = obs?.start();
  if (obsStarted && !obsStarted.ok) console.warn(obsStarted.error.message);
  // Twitch asks apps to validate tokens hourly; this also refreshes the owner's token before it lapses.
  const ownerMaintenance = ownerTwitch
    ? setInterval(() => {
        const token = ownerTwitch?.token;
        const owner = token?.ownerId();
        if (!token || !owner?.ok || owner.value === null) return;
        void token.account().then((account) => {
          if (!account.ok)
            console.warn("owner_token_maintenance_failed", { code: account.error.code });
        });
      }, 60 * 60_000)
    : null;

  // Giveaway entrants and call submissions arrive at chat speed; streams get at most one change per second each.
  let fingerprints = ownerTwitchRuntime?.fingerprints() ?? null;
  const twitchWatcher = ownerTwitchRuntime
    ? setInterval(() => {
        if (hub.subscribers() === 0 || !fingerprints) return;
        const next = ownerTwitchRuntime.fingerprints();
        if (next.giveaways !== fingerprints.giveaways) hub.publish("giveaways");
        if (next.calls !== fingerprints.calls) hub.publish("calls");
        fingerprints = next;
      }, 1000)
    : null;
  function shutdownLocalServer(): void {
    obs?.close();
    if (ownerMaintenance) clearInterval(ownerMaintenance);
    if (twitchWatcher) clearInterval(twitchWatcher);
    // The tunnel closes first so no new remote request arrives while listeners stop.
    (remote ? remote.close() : Promise.resolve())
      .then(() =>
        Promise.all([
          ...servers.map((server) => server.stop(true)),
          twitch?.close(),
          ownerTwitchRuntime?.close(),
          ownerStreamLive?.close(),
          ownerWhispers?.close(),
          host?.unregister(),
        ]),
      )
      .then(() => {
        database.close();
        process.exit(0);
      })
      .catch(() => {
        console.error("Local ledger shutdown failed; check the database on the next start.");
        process.exit(1);
      });
  }
  process.once("SIGINT", shutdownLocalServer);
  process.once("SIGTERM", shutdownLocalServer);
}
