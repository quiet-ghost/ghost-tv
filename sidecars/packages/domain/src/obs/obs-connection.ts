import { z } from "zod";
import { sealedSecretSchema } from "../host/host-workspaces.ts";
import { LedgerResult } from "../ledger-result.ts";

/** OBS's own WebSocket server default (Tools → WebSocket Server Settings). */
export const obsDefaultPort = 4455;

const portSchema = z.number().int().min(1).max(65_535);

/** What is saved: the password only ever sealed under the device keyring key. */
export const obsStoredConnectionSchema = z.object({
  enabled: z.boolean(),
  host: z.string().min(1).max(253),
  port: portSchema,
  password: sealedSecretSchema.nullable(),
});
export type ObsStoredConnection = z.infer<typeof obsStoredConnectionSchema>;

export type ObsConnectionStore = {
  read(): LedgerResult<ObsStoredConnection>;
  write(connection: ObsStoredConnection): LedgerResult<void>;
};

/** The settings as clients see them: whether a password is saved, never the password. */
export const obsConnectionSettingsSchema = z.object({
  enabled: z.boolean(),
  host: z.string(),
  port: portSchema,
  hasPassword: z.boolean(),
});
export type ObsConnectionSettings = z.infer<typeof obsConnectionSettingsSchema>;

/** A password change is explicit, so saving other fields never needs the password again. */
export const obsPasswordInputSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("keep") }),
  z.object({ kind: z.literal("set"), value: z.string().min(1).max(256) }),
  z.object({ kind: z.literal("clear") }),
]);
export type ObsPasswordInput = z.infer<typeof obsPasswordInputSchema>;

/** `PUT /api/obs/connection` and `POST /api/obs/connection/test`. */
export const obsConnectionInputSchema = z.object({
  enabled: z.boolean(),
  host: z.string().trim().min(1).max(253),
  port: portSchema,
  password: obsPasswordInputSchema,
});
export type ObsConnectionInput = z.infer<typeof obsConnectionInputSchema>;

/** Where to connect, with the password opened for this attempt only. */
export type ObsTarget = {
  readonly host: string;
  readonly port: number;
  readonly password: string | null;
};

const ipv4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/;
const hostname =
  /^(?=.{1,253}$)[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$/;
/** Names that only resolve on a home network, VPN or this computer. */
const localSuffixes = [
  ".local",
  ".lan",
  ".home",
  ".home.arpa",
  ".internal",
  ".localdomain",
  ".ts.net",
];

function privateIpv4(text: string): boolean {
  const parts = ipv4.exec(text)?.slice(1).map(Number);
  if (!parts || parts.some((part) => part > 255)) return false;
  const [a = -1, b = -1] = parts;
  return (
    a === 127 ||
    a === 10 ||
    (a === 172 && b >= 16 && b <= 31) ||
    (a === 192 && b === 168) ||
    (a === 169 && b === 254) ||
    // Tailscale and other carrier-grade NAT VPN addresses.
    (a === 100 && b >= 64 && b <= 127)
  );
}

function privateIpv6(text: string): boolean {
  if (!/^[0-9a-f:]+$/.test(text) || !text.includes(":")) return false;
  return text === "::1" || /^f[cd][0-9a-f]{0,2}:/.test(text) || /^fe[89ab][0-9a-f]?:/.test(text);
}

/**
 * Accepts this computer or a host on the local network (a private address, or a name such as `stream-pc.local`).
 * OBS's WebSocket server speaks plain `ws://`, so a public internet host would expose stream control.
 */
export function parseObsHost(input: string): LedgerResult<string> {
  const text = input
    .trim()
    .toLowerCase()
    .replace(/^\[(.*)\]$/, "$1");
  if (privateIpv4(text) || privateIpv6(text)) return LedgerResult.ok(text);
  if (ipv4.test(text) || text.includes(":"))
    return LedgerResult.error(
      "invalid_input",
      "OBS must run on this computer or your local network: enter 127.0.0.1, a private address such as 192.168.1.20, or a local name. Nothing was saved.",
    );
  if (
    hostname.test(text) &&
    (text === "localhost" || !text.includes(".") || localSuffixes.some((end) => text.endsWith(end)))
  )
    return LedgerResult.ok(text);
  return LedgerResult.error(
    "invalid_input",
    "Enter the address of the computer running OBS on your local network (for example 127.0.0.1, 192.168.1.20 or stream-pc.local). Nothing was saved.",
  );
}

/** `host:port` as people type it; IPv6 in brackets. */
export function obsAddress(host: string, port: number): string {
  return host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
}

export const ObsConnection = {
  initial: {
    enabled: false,
    host: "127.0.0.1",
    port: obsDefaultPort,
    password: null,
  } satisfies ObsStoredConnection,
  settings(stored: ObsStoredConnection): ObsConnectionSettings {
    return {
      enabled: stored.enabled,
      host: stored.host,
      port: stored.port,
      hasPassword: stored.password !== null,
    };
  },
} as const;
