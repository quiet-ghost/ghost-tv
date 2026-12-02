import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { loadServerSettings } from "./server-environment.ts";
import type { ServerSettings } from "./server-environment.ts";
import type { ServiceLayout } from "./service-layout.ts";
import { loadTwitchSettings } from "./twitch-settings.ts";
import type { TwitchSettings } from "./twitch-settings.ts";

/** Everything one service process needs from its environment and private settings files. */
export type ServiceSettings = {
  readonly server: ServerSettings;
  /** Null when no Twitch application is configured; Twitch routes stay disabled. */
  readonly twitch: TwitchSettings | null;
  /** Public Twitch client for the owner's Device Code sign-in; null leaves sign-in unconfigured. */
  readonly ownerSignIn: { readonly clientId: string } | null;
};

/** Explicit environment values win; the layout supplies the database default and the saved overlay file. */
export function loadServiceSettings(
  layout: ServiceLayout,
  environment: Readonly<NodeJS.ProcessEnv>,
): LedgerResult<ServiceSettings> {
  const server = loadServerSettings(
    { DB_PATH: layout.defaultDatabase, ...environment },
    layout.overlaySettingsFile,
  );
  if (!server.ok) return server;
  const twitch = loadTwitchSettings(environment, environment["TWITCH_SETTINGS_FILE"]);
  if (!twitch.ok) return twitch;
  // A public client ID is not a secret. The compiled service supplies ghost-stream's own (`builtInTwitchClientId`);
  // an empty value turns sign-in off.
  const clientId = environment["GHOST_STREAM_TWITCH_CLIENT_ID"] || undefined;
  if (clientId !== undefined && !/^[a-z0-9]{1,64}$/.test(clientId))
    return LedgerResult.error(
      "invalid_input",
      "GHOST_STREAM_TWITCH_CLIENT_ID is not a Twitch client ID (lowercase letters and digits). Fix it and restart; nothing was opened.",
    );
  return LedgerResult.ok({
    server: server.value,
    twitch: twitch.value,
    ownerSignIn: clientId === undefined ? null : { clientId },
  });
}

/**
 * ghost-stream's own registered Twitch application (a public client: Device Code sign-in, no secret). Client IDs are
 * public; the compiled service uses this one unless `GHOST_STREAM_TWITCH_CLIENT_ID` overrides it. It is ghost-tv's own
 * app (`BUILT_IN_CLIENT_ID` in `crates/twitch-core/src/helix.rs`, whose tests check the two agree).
 */
export const builtInTwitchClientId = "4w2n6x6uxch9j90duf8wx4kp8yct3i";

/** Default remote listener port (the tunnel target), next to the standalone owner port 3090. */
const defaultRemotePort = 3091;

/** The standalone service's remote listener port: unprivileged, and distinct from the owner listener. */
export function loadRemotePort(
  environment: Readonly<NodeJS.ProcessEnv>,
  ownerPort: number,
): LedgerResult<number> {
  const text = environment["GHOST_STREAM_REMOTE_PORT"];
  if (text === undefined) return LedgerResult.ok(defaultRemotePort);
  const port = /^\d{1,5}$/.test(text) ? Number(text) : Number.NaN;
  if (!(port >= 1024 && port <= 65535) || port === ownerPort)
    return LedgerResult.error(
      "invalid_input",
      `GHOST_STREAM_REMOTE_PORT must be a port from 1024 to 65535 that differs from the owner port ${ownerPort}. Fix it and restart; nothing was opened.`,
    );
  return LedgerResult.ok(port);
}
