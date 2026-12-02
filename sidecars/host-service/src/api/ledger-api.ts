import { Hono } from "hono";
import { z } from "zod";
import { bodyLimit } from "hono/body-limit";
import { compress } from "hono/compress";
import type { LedgerStore } from "@ghost-stream/domain/ledger/ledger-store.ts";
import type { FxSource, FxStore } from "@ghost-stream/domain/fx/fx-report.ts";
import {
  ReportFilter,
  HistoryFilter,
  GameTimelineFilter,
} from "@ghost-stream/domain/ledger/ledger-query.ts";
import { GameTimeline } from "@ghost-stream/domain/ledger/game-timeline.ts";
import { LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor, LedgerProfileId } from "@ghost-stream/domain/ledger-profile.ts";
import { ProfileReport } from "@ghost-stream/domain/ledger/profile-report.ts";
import { LedgerReport } from "@ghost-stream/domain/ledger/ledger-report.ts";
import type { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { RainbetCsv } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import { readCsvUpload } from "./imports/csv-upload";
import { createWalletApi } from "./wallet/wallet-api";
import { createBonusHuntApi } from "./hunts/bonus-hunt-api";
import type { GameCatalogSource } from "@ghost-stream/domain/catalog/game-catalog.ts";
import { createGameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import type { GameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import { createGamePickerApi } from "./catalog/game-picker-api";
import { readGamePickerRandom } from "../adapters/catalog/game-picker-random";
import { createAntePricesApi } from "./ante-prices/ante-prices-api";
import type { AntePriceEvidence } from "@ghost-stream/domain/ante-prices/ante-prices.ts";
import { antePriceEvidence } from "@ghost-stream/domain/reference-data/ante-prices/ante-price-evidence.ts";
import { createHuntOverlayApi } from "./overlays/hunt-overlay-api";
import type { HuntOverlayRuntime } from "./overlays/hunt-overlay-api";
import { ledgerFailureResponse as failureResponse } from "./ledger-failure-response";
import { createTwitchAuthApi } from "./twitch/twitch-auth-api";
import type { TwitchAuthRuntime } from "./twitch/twitch-auth-api";
import { createMembersApi } from "./host/members-api";
import { createOwnerSignInApi } from "./host/owner-sign-in-api";
import type { OwnerSignIn } from "./host/owner-sign-in-api";
import type { HostPairing } from "@ghost-stream/domain/host/host-pairing.ts";
import type { HostRemote } from "@ghost-stream/domain/host/host-remote.ts";
import { createHostRemoteApi } from "./host/host-remote-api";
import { createHostPreferencesApi } from "./host/host-preferences-api";
import type { HostPreferencesStore } from "@ghost-stream/domain/host/host-preferences.ts";
import { createWorkspacesApi } from "./host/workspaces-api";
import { createOwnerOverviewApi } from "./twitch/owner-overview-api";
import { createOwnerStreamApi } from "./twitch/owner-stream-api";
import type { OwnerStream } from "@ghost-stream/domain/twitch/stream/twitch-stream.ts";
import type { OwnerStreamLive } from "@ghost-stream/domain/twitch/stream/twitch-stream-live.ts";
import { createOwnerChatApi } from "./chat/owner-chat-api";
import { createOwnerWhispersApi } from "./twitch/owner-whispers-api";
import type { OwnerWhispers } from "@ghost-stream/domain/twitch/whispers/twitch-whispers.ts";
import { createOwnerModerationApi } from "./moderation/owner-moderation-api";
import { createObsApi } from "./obs/obs-api";
import type { ObsMonitor } from "@ghost-stream/domain/obs/obs-monitor.ts";
import type { OwnerOverview } from "@ghost-stream/domain/twitch/overview/twitch-overview.ts";
import type { WorkspaceJoin } from "@ghost-stream/domain/host/host-workspaces.ts";
import type { HostEvents } from "@ghost-stream/domain/host/host-events.ts";
import { createEventsApi } from "./events/events-api";
import { createGameCallApi } from "./twitch/calls/game-call-api";
import { createGiveawayApi } from "./twitch/giveaways/giveaway-api";
import { streamRoleFreshnessMs } from "../server/owner-twitch-runtime";
import type { OwnerTwitchRuntime } from "../server/owner-twitch-runtime";
import type { HostEventSources } from "./events/events-api";
import type { HostMemberStore } from "@ghost-stream/domain/host/host-members.ts";
import { LedgerView, ledgerGameExportSchema } from "@ghost-stream/domain/ledger/ledger-view.ts";
import {
  GameTable,
  gameTableColumnSchema,
  gameTableFormSchema,
} from "@ghost-stream/domain/ledger/game-table.ts";

type LedgerApiDependencies = {
  readonly ledger: LedgerStore;
  readonly fx: FxStore;
  readonly fxSource: FxSource;
  readonly resolveActor: (request: Request) => Promise<LedgerResult<LedgerActor>>;
  readonly now: () => Date;
  readonly catalogSource?: GameCatalogSource;
  readonly catalog?: GameCatalogService;
  /** Ante evidence; defaults to the shipped catalog, empty until the ante data pack exists. */
  readonly anteEvidence?: readonly AntePriceEvidence[];
  readonly pickerRandom?: () => number;
  readonly overlay?: HuntOverlayRuntime | null;
  readonly twitch?: TwitchAuthRuntime | null;
  /** Paired members; absent where pairing is not offered. */
  readonly members?: HostMemberStore | null;
  /** Invites and member sessions; standalone service only. */
  readonly pairing?: HostPairing | null;
  readonly inviteUrl?: (code: string) => string | null;
  /** Hosting through OpenTunnel; standalone service only. */
  readonly remote?: HostRemote | null;
  /** The owner's install preferences (enabled tools); owner listener only. */
  readonly preferences?: HostPreferencesStore | null;
  /** Stream status for any channel, read with this device owner's own token (standalone only). */
  readonly overview?: OwnerOverview | null;
  /** The owner's Stream Manager on their own channel, with their own token (standalone only). */
  readonly stream?: OwnerStream | null;
  /** The stream manager kept current over EventSub while a window watches it. */
  readonly streamLive?: OwnerStreamLive | null;
  /** The owner's whispers with their own token (standalone only). */
  readonly whispers?: OwnerWhispers | null;
  /** Workspaces this device joined (owner listener only). */
  readonly workspaces?: WorkspaceJoin | null;
  /** Giveaways and calls on the owner's grant (standalone); routes act as the listener's ledger actor. */
  readonly ownerTwitch?: OwnerTwitchRuntime | null;
  /** The authenticated event stream; absent where no writer publishes changes. */
  readonly events?: { readonly hub: HostEvents; readonly sources: HostEventSources } | null;
  /** The owner's Device Code sign-in; absent or null when no public Twitch client is configured. */
  readonly ownerSignIn?: OwnerSignIn | null;
  /** This device's OBS (standalone owner listener only). */
  readonly obs?: ObsMonitor | null;
};
type LedgerApiContext = { Variables: { actor: LedgerActor } };

/** HTTP routes are runtime-neutral; authenticated identity and database access are injected. */
const gameExportQuerySchema = z.object({
  form: gameTableFormSchema.default("all"),
  sort: gameTableColumnSchema.default("pnl"),
  direction: z.enum(["asc", "desc"]).default("desc"),
});

export function createLedgerApi(dependencies: LedgerApiDependencies) {
  const app = new Hono<LedgerApiContext>();
  const reports = ProfileReport.create(dependencies.ledger, dependencies.fx);
  const timelines = GameTimeline.create(dependencies.ledger, dependencies.fx);
  const catalog =
    dependencies.catalog ??
    createGameCatalogService(
      dependencies.ledger.catalog,
      dependencies.catalogSource ?? null,
      dependencies.now,
    );
  app.use(
    "/api/*",
    bodyLimit({
      maxSize: RainbetCsv.maxBytes + 64 * 1024,
      onError: () =>
        failureResponse({
          code: "invalid_input",
          message:
            "Upload exceeds the 20 MiB import limit. Choose a smaller export; existing history is preserved.",
        }),
    }),
  );
  app.use("/api/*", async (context, next) => {
    context.header("Cache-Control", "no-store");
    const actor = await dependencies.resolveActor(context.req.raw);
    if (!actor.ok) return failureResponse(actor.error);
    context.set("actor", actor.value);
    await next();
  });
  for (const path of [
    "/api/report",
    "/api/game-timeline",
    "/api/game-timeline/view",
    "/api/report/games/export",
    "/api/history",
    "/api/comparison",
    "/api/wallet",
    "/api/game-picker",
    "/api/game-picker/spin",
    "/api/ante-prices",
    "/api/ante-prices/view",
  ]) {
    app.use(path, compress());
  }
  app.onError((error) => {
    console.error("ledger_request_failure", { cause: error.name });
    return failureResponse({
      code: "request_failed",
      message:
        "The request could not be completed. Reload to check the current import status; check the local server logs if it persists.",
    });
  });
  app.route("/api/wallet", createWalletApi(dependencies.ledger, dependencies.fx, dependencies.now));
  app.route("/api/twitch", createTwitchAuthApi(dependencies.twitch ?? null));
  app.route(
    "/api/hunt-overlay",
    createHuntOverlayApi(dependencies.ledger.overlays, dependencies.overlay ?? null),
  );
  app.route(
    "/api/hunts",
    createBonusHuntApi(
      dependencies.ledger,
      dependencies.fx,
      dependencies.fxSource,
      dependencies.now,
      catalog,
    ),
  );
  app.route(
    "/api/game-picker",
    createGamePickerApi(
      dependencies.ledger.catalog,
      catalog,
      dependencies.pickerRandom ?? readGamePickerRandom,
    ),
  );
  app.route(
    "/api/ante-prices",
    createAntePricesApi(
      dependencies.ledger.catalog,
      catalog,
      dependencies.anteEvidence ?? antePriceEvidence,
    ),
  );
  app.route(
    "/api/members",
    createMembersApi(
      dependencies.members ?? null,
      dependencies.pairing ?? null,
      dependencies.inviteUrl,
    ),
  );
  app.route("/api/host/sign-in", createOwnerSignInApi(dependencies.ownerSignIn ?? null));
  app.route("/api/host/remote", createHostRemoteApi(dependencies.remote ?? null));
  app.route("/api/host/preferences", createHostPreferencesApi(dependencies.preferences ?? null));
  app.route("/api/workspaces", createWorkspacesApi(dependencies.workspaces ?? null));
  app.route("/api/overview", createOwnerOverviewApi(dependencies.overview ?? null));
  app.route(
    "/api/stream",
    createOwnerStreamApi(dependencies.stream ?? null, dependencies.streamLive ?? null),
  );
  app.route("/api/whispers", createOwnerWhispersApi(dependencies.whispers ?? null));
  app.route("/api/chat", createOwnerChatApi(dependencies.ownerTwitch?.chat ?? null));
  app.route(
    "/api/moderation",
    createOwnerModerationApi(dependencies.ownerTwitch?.moderation ?? null),
  );
  app.route("/api/obs", createObsApi(dependencies.obs ?? null));
  const ownerTwitch = dependencies.ownerTwitch;
  if (ownerTwitch) {
    app.route(
      "/api/calls",
      createGameCallApi(ownerTwitch.calls, async ({ actor }) => ownerTwitch.identity(actor)),
    );
    // Commands re-check a member's moderator role with Twitch; reads accept a recent check.
    app.route(
      "/api/giveaways",
      createGiveawayApi(ownerTwitch.giveaways, async ({ actor, write }) =>
        ownerTwitch.giveawayActor(actor, write ? 0 : streamRoleFreshnessMs),
      ),
    );
  }
  if (dependencies.events)
    app.route(
      "/api/events",
      createEventsApi({
        events: dependencies.events.hub,
        sources: dependencies.events.sources,
        resolveActor: dependencies.resolveActor,
      }),
    );
  app.get("/api/profiles", (context) => {
    const actor = context.get("actor");
    return context.json(LedgerProfile.access(actor));
  });
  app.get("/api/workspace", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const result = await dependencies.ledger.workspace(LedgerProfile.ownerId(profile.value));
    return result.ok ? context.json(result.value) : failureResponse(result.error);
  });
  app.post("/api/imports/preview", async (context) => {
    const upload = await readCsvUpload(context.req.raw, dependencies.now, context.get("actor"));
    if (!upload.ok) return failureResponse(upload.error);
    const result = await dependencies.ledger.previewImport(
      LedgerProfile.ownerId(upload.value.profileId),
      upload.value.input,
    );
    return result.ok
      ? context.json({ profileId: upload.value.profileId, summary: result.value })
      : failureResponse(result.error);
  });
  app.post("/api/imports", async (context) => {
    const upload = await readCsvUpload(context.req.raw, dependencies.now, context.get("actor"));
    if (!upload.ok) return failureResponse(upload.error);
    const result = await dependencies.ledger.importBets(
      LedgerProfile.ownerId(upload.value.profileId),
      upload.value.input,
      upload.value.metadata,
    );
    return result.ok
      ? context.json({ profileId: upload.value.profileId, summary: result.value })
      : failureResponse(result.error);
  });
  app.get("/api/report", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = ReportFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message:
          filter.error.issues[0]?.message ??
          "Report filters are invalid. Reset the filters and retry.",
      });
    const detail = z
      .enum(["full", "summary"])
      .default("full")
      .safeParse(context.req.query("detail"));
    if (!detail.success)
      return failureResponse({
        code: "invalid_input",
        message: "Choose a full report or summary.",
      });
    const report = await reports.build(profile.value, filter.data, detail.data);
    return report.ok
      ? context.json(detail.data === "summary" ? LedgerReport.summary(report.value) : report.value)
      : failureResponse(report.error);
  });
  /** The report ready to show, amounts formatted by the service (the desktop client renders it as is). */
  app.get("/api/report/view", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = ReportFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message:
          filter.error.issues[0]?.message ??
          "Report filters are invalid. Reset the filters and retry.",
      });
    const detail = z
      .enum(["full", "summary"])
      .default("full")
      .safeParse(context.req.query("detail"));
    if (!detail.success)
      return failureResponse({
        code: "invalid_input",
        message: "Choose a full report or summary.",
      });
    const report = await reports.build(profile.value, filter.data, detail.data);
    return report.ok
      ? context.json(LedgerView.report(report.value))
      : failureResponse(report.error);
  });
  /** The game table as CSV with exact amounts, filtered by form and sorted like the client's table. */
  app.get("/api/report/games/export", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = ReportFilter.schema.safeParse(context.req.query());
    const table = gameExportQuerySchema.safeParse(context.req.query());
    if (!filter.success || !table.success)
      return failureResponse({
        code: "invalid_input",
        message:
          filter.error?.issues[0]?.message ??
          "Choose a game form, sort column, and direction for the export.",
      });
    const report = await reports.build(profile.value, filter.data, "full");
    if (!report.ok) return failureResponse(report.error);
    const { form, sort, direction } = table.data;
    const games = GameTable.select(report.value.games, form, sort, direction);
    const { currency, kind } = report.value.valuation;
    return context.json(
      ledgerGameExportSchema.parse({
        fileName: `rainbet-games-${currency}-${kind}.csv`,
        csv: GameTable.csv(games, report.value.valuation),
      }),
    );
  });
  app.get("/api/game-timeline", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = GameTimelineFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message: filter.error.issues[0]?.message ?? "Select a game, provider, and valid bet range.",
      });
    const result = await timelines.load(profile.value, filter.data);
    return result.ok ? context.json(result.value) : failureResponse(result.error);
  });
  /** One game's timeline ready to show; same filters and grant as `/api/game-timeline`. */
  app.get("/api/game-timeline/view", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = GameTimelineFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message: filter.error.issues[0]?.message ?? "Select a game, provider, and valid bet range.",
      });
    const result = await timelines.load(profile.value, filter.data);
    return result.ok
      ? context.json(LedgerView.timeline(result.value))
      : failureResponse(result.error);
  });
  app.get("/api/comparison", async (context) => {
    if (context.get("actor").role !== "owner")
      return failureResponse({
        code: "access_denied",
        message: "Profile comparisons are available to the owner only.",
      });
    const filter = ReportFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message: filter.error.issues[0]?.message ?? "Comparison filters are invalid.",
      });
    const report = await reports.compare(filter.data);
    return report.ok ? context.json(report.value) : failureResponse(report.error);
  });
  app.get("/api/currencies", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = ReportFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message: filter.error.issues[0]?.message ?? "Currency filters are invalid.",
      });
    const result = await reports.currencies(profile.value, filter.data);
    return result.ok ? context.json(result.value) : failureResponse(result.error);
  });
  /** Native per-currency totals ready to show; same filters and grant as `/api/currencies`. */
  app.get("/api/currencies/view", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = ReportFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message: filter.error.issues[0]?.message ?? "Currency filters are invalid.",
      });
    const result = await reports.currencies(profile.value, filter.data);
    return result.ok
      ? context.json(LedgerView.currencies(result.value.currencies))
      : failureResponse(result.error);
  });
  app.get("/api/history", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = HistoryFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message:
          filter.error.issues[0]?.message ?? "History filters are invalid. Reset them and retry.",
      });
    const result = await dependencies.ledger.betHistory(
      LedgerProfile.ownerId(profile.value),
      filter.data,
    );
    return result.ok ? context.json(result.value) : failureResponse(result.error);
  });
  /** One history page ready to show. */
  app.get("/api/history/view", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return failureResponse(profile.error);
    const filter = HistoryFilter.schema.safeParse(context.req.query());
    if (!filter.success)
      return failureResponse({
        code: "invalid_input",
        message:
          filter.error.issues[0]?.message ?? "History filters are invalid. Reset them and retry.",
      });
    const result = await dependencies.ledger.betHistory(
      LedgerProfile.ownerId(profile.value),
      filter.data,
    );
    return result.ok
      ? context.json(LedgerView.history(result.value))
      : failureResponse(result.error);
  });
  app.get("/api/fx", async (context) => {
    const result = await dependencies.fx.readQuotes();
    if (!result.ok) return failureResponse(result.error);
    const dates = result.value.map((quote) => quote.date).toSorted();
    const fetched = result.value.map((quote) => quote.fetchedAt).toSorted();
    return context.json({
      quotes: result.value.length,
      from: dates[0] ?? null,
      to: dates.at(-1) ?? null,
      fetchedAt: fetched.at(-1) ?? null,
    });
  });
  app.post("/api/fx/refresh", async (context) => {
    const actor = context.get("actor");
    const requested = context.req.query("profile");
    let profiles: readonly LedgerProfileId[];
    if (requested === "all") {
      if (actor.role !== "owner")
        return failureResponse({
          code: "access_denied",
          message: "Updating rates across profiles is available to the owner only.",
        });
      profiles = LedgerProfile.ids;
    } else {
      const profile = LedgerProfile.select(actor, requested, "history.read");
      if (!profile.ok) return failureResponse(profile.error);
      profiles = [profile.value];
    }
    let from: string | null = null;
    let to: string | null = null;
    for (const profile of profiles) {
      const workspace = await dependencies.ledger.workspace(LedgerProfile.ownerId(profile));
      if (!workspace.ok) return failureResponse(workspace.error);
      if (workspace.value.from && (from === null || workspace.value.from < from))
        from = workspace.value.from;
      if (workspace.value.to && (to === null || workspace.value.to > to)) to = workspace.value.to;
      const wallet = await dependencies.ledger.wallet.workspace(LedgerProfile.ownerId(profile));
      if (!wallet.ok) return failureResponse(wallet.error);
      for (const row of wallet.value.records) {
        if (row.status !== "complete") continue;
        if (from === null || row.updatedAt < from) from = row.updatedAt;
        if (to === null || row.updatedAt > to) to = row.updatedAt;
      }
    }
    if (!from || !to)
      return failureResponse({
        code: "invalid_input",
        message: "Import bets or wallet history before requesting historical reference rates.",
      });
    const quotes = await dependencies.fxSource.load(
      from.slice(0, 10),
      to.slice(0, 10),
      context.req.raw.signal,
    );
    if (!quotes.ok) return failureResponse(quotes.error);
    const saved = await dependencies.fx.saveQuotes(quotes.value);
    return saved.ok ? context.json({ quotes: saved.value }) : failureResponse(saved.error);
  });
  app.all("/api/*", () =>
    failureResponse({
      code: "invalid_input",
      message: "Unknown ledger endpoint. Reload the application and retry.",
    }),
  );
  return app;
}
