import { z } from "zod";
import { readFileSync } from "node:fs";
import { parseEnv } from "node:util";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import type { TailnetNetwork } from "./tailnet-network.ts";

const callbackSchema = z.url().refine((text) => {
  const url = new URL(text);
  return (
    !url.username &&
    !url.password &&
    !url.search &&
    !url.hash &&
    url.pathname === "/api/twitch/callback" &&
    (url.protocol === "https:" ||
      (url.protocol === "http:" && ["localhost", "127.0.0.1"].includes(url.hostname)))
  );
}, "Use HTTPS (or HTTP loopback) with the exact /api/twitch/callback path.");

/** Only Twitch settings are accepted in the private development credential file. */
export const twitchEnvironmentSchema = z.strictObject({
  TWITCH_CLIENT_ID: z
    .string()
    .regex(/^[a-zA-Z0-9]+$/)
    .max(128)
    .optional(),
  TWITCH_CLIENT_SECRET: z.string().min(1).max(256).optional(),
  TWITCH_REDIRECT_URI: callbackSchema.optional(),
  TWITCH_TOKEN_KEY: z
    .string()
    .regex(/^[a-fA-F0-9]{64}$/)
    .optional(),
  // Removed: the host owner and paired members replace these fixed IDs. Present values are rejected below.
  TWITCH_GHOST_ID: twitchUserIdSchema.optional(),
});
const removedTwitchSettings = ["TWITCH_GHOST_ID"] as const;

/** Complete configuration is required before any OAuth endpoint becomes available. */
export type TwitchSettings = {
  readonly clientId: string;
  readonly clientSecret: string;
  readonly redirectUri: string;
  readonly tokenKey: string;
};

/** Field names, never values, are safe to report for partial or invalid private configuration. */
export function parseTwitchSettings(
  environment: Readonly<NodeJS.ProcessEnv>,
): LedgerResult<TwitchSettings | null> {
  const selected = Object.fromEntries(
    twitchEnvironmentSchema.keyof().options.flatMap((key) => {
      const value = environment[key];
      return value === undefined ? [] : [[key, value]];
    }),
  );
  if (Object.keys(selected).length === 0) return LedgerResult.ok(null);
  const parsed = twitchEnvironmentSchema.safeParse(selected);
  if (!parsed.success)
    return LedgerResult.error(
      "invalid_input",
      `Invalid Twitch settings: ${[...new Set(parsed.error.issues.map((issue) => issue.path[0]))].join(", ")}. Check the private configuration and restart; values were not logged.`,
    );
  const input = parsed.data;
  const removed = removedTwitchSettings.filter((key) => input[key] !== undefined);
  if (removed.length > 0)
    return LedgerResult.error(
      "invalid_input",
      `${removed.join(", ")} ${removed.length === 1 ? "is" : "are"} no longer used: the install's owner (Twitch sign-in) and paired members replace the fixed member IDs. Remove ${removed.length === 1 ? "it" : "them"} and restart.`,
    );
  if (
    !input.TWITCH_CLIENT_ID ||
    !input.TWITCH_CLIENT_SECRET ||
    !input.TWITCH_REDIRECT_URI ||
    !input.TWITCH_TOKEN_KEY
  ) {
    return LedgerResult.error(
      "invalid_input",
      "Twitch setup requires TWITCH_CLIENT_ID, TWITCH_CLIENT_SECRET, TWITCH_REDIRECT_URI, and TWITCH_TOKEN_KEY together. Complete the private configuration and restart.",
    );
  }
  return LedgerResult.ok({
    clientId: input.TWITCH_CLIENT_ID,
    clientSecret: input.TWITCH_CLIENT_SECRET,
    redirectUri: input.TWITCH_REDIRECT_URI,
    tokenKey: input.TWITCH_TOKEN_KEY,
  });
}

/** An optional private file accepts only Twitch keys; a missing file leaves the feature unconfigured. */
export function loadTwitchSettings(
  environment: Readonly<NodeJS.ProcessEnv>,
  filename?: string,
): LedgerResult<TwitchSettings | null> {
  let saved: NodeJS.ProcessEnv = {};
  if (filename) {
    try {
      const parsed = twitchEnvironmentSchema.safeParse(parseEnv(readFileSync(filename, "utf8")));
      if (!parsed.success)
        return LedgerResult.error(
          "invalid_input",
          "The private Twitch settings file contains invalid or unrelated settings. Use only documented TWITCH_* keys; values were not logged.",
        );
      saved = parsed.data;
    } catch (error) {
      if (!(error instanceof Error && "code" in error && error.code === "ENOENT"))
        return LedgerResult.error(
          "storage_unavailable",
          "Could not read the private Twitch settings file. Check its permissions and dotenv syntax, then restart.",
        );
    }
  }
  return parseTwitchSettings({ ...saved, ...environment });
}

/** A local HTTPS callback must be on this machine's advertised tailnet. */
export function validateTwitchOrigin(
  settings: TwitchSettings | null,
  network: TailnetNetwork,
  ports: readonly number[],
): LedgerResult<string | null> {
  if (!settings) return LedgerResult.ok(null);
  const url = new URL(settings.redirectUri);
  const loopback = ["localhost", "127.0.0.1"].includes(url.hostname);
  const tailnet = network.kind === "connected" && network.hostnames.includes(url.hostname);
  if (
    (url.protocol === "http:" && loopback && ports.includes(Number(url.port))) ||
    (url.protocol === "https:" && tailnet)
  )
    return LedgerResult.ok(url.origin);
  return LedgerResult.error(
    "invalid_input",
    "Use a loopback dashboard port or this machine's HTTPS Tailscale hostname for TWITCH_REDIRECT_URI. Configure a separate Tailscale Serve port for phone sign-in.",
  );
}
