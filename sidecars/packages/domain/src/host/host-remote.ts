import { z } from "zod";
import { LedgerResult } from "../ledger-result.ts";

/** Shown before hosting is first enabled, and returned with every status so clients show the same text. */
export const hostRemoteNotice =
  "Hosting makes this install reachable from the internet through OpenTunnel (opentunnel.xyz unless OPENTUNNEL_API is set). Traffic is encrypted end to end, and every request still needs a paired member's session; the owner tools stay on this device. Stop hosting at any time.";

export const hostRemoteSettingsSchema = z.object({
  /** The owner accepted the notice and started hosting once; later starts need no notice. */
  consented: z.boolean(),
  /** Hosting resumes on the next start while enabled. */
  enabled: z.boolean(),
  /** Random route label; kept across stop/start so paired members' saved links keep working. */
  route: z
    .string()
    .regex(/^[a-f0-9]{16}$/)
    .nullable(),
});
export type HostRemoteSettings = z.infer<typeof hostRemoteSettingsSchema>;

export type HostRemoteStore = {
  read(): LedgerResult<HostRemoteSettings>;
  write(settings: HostRemoteSettings): LedgerResult<void>;
};

/** What the tunnel is doing right now; never persisted. */
export const hostTunnelStateSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("off") }),
  z.object({ kind: z.literal("connecting") }),
  z.object({ kind: z.literal("online"), url: z.url() }),
  z.object({ kind: z.literal("reconnecting"), url: z.url() }),
  z.object({
    kind: z.literal("failed"),
    message: z.string(),
    retryAt: z.iso.datetime().nullable(),
  }),
]);
export type HostTunnelState = z.infer<typeof hostTunnelStateSchema>;

export type HostTunnelConnection = {
  readonly url: string;
  close(): Promise<void>;
};

/** Opens one route to the remote listener. `onState` reports reconnects and a stop after the first attach. */
export type HostTunnel = {
  open(
    route: string,
    onState: (state: { readonly kind: "online" | "reconnecting" | "stopped" }) => void,
  ): Promise<LedgerResult<HostTunnelConnection>>;
};

export const hostRemoteStatusSchema = hostRemoteSettingsSchema.extend({
  state: hostTunnelStateSchema,
  notice: z.string(),
});
export type HostRemoteStatus = z.infer<typeof hostRemoteStatusSchema>;

/** Delays between attempts after a failed connect or an unexpected stop; the last one repeats. */
export const hostRemoteRetryMs = [5_000, 15_000, 60_000, 300_000] as const;

const randomRoute = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(8)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");

/**
 * Owner-controlled hosting: consent, a stable random route, and one tunnel to the remote listener while enabled.
 * Each start gets a generation; results from an older generation (after stop or close) are discarded.
 */
export function createHostRemote(dependencies: {
  readonly store: HostRemoteStore;
  readonly tunnel: HostTunnel;
  readonly now: () => Date;
  /** Runs `run` after `ms`; returns a cancel function. */
  readonly schedule: (run: () => void, ms: number) => () => void;
}) {
  const { store, tunnel, now, schedule } = dependencies;
  let state: HostTunnelState = { kind: "off" };
  let connection: HostTunnelConnection | null = null;
  let generation = 0;
  let failures = 0;
  let cancelRetry: (() => void) | null = null;

  const disconnect = async () => {
    generation++;
    cancelRetry?.();
    cancelRetry = null;
    const open = connection;
    connection = null;
    await open?.close();
  };

  const retry = (current: number, route: string, message: string) => {
    const delay = hostRemoteRetryMs[Math.min(failures, hostRemoteRetryMs.length - 1)] ?? 300_000;
    failures++;
    state = {
      kind: "failed",
      message,
      retryAt: new Date(now().getTime() + delay).toISOString(),
    };
    cancelRetry = schedule(() => {
      cancelRetry = null;
      if (current === generation) void connect(current, route);
    }, delay);
  };

  async function connect(current: number, route: string): Promise<void> {
    state = { kind: "connecting" };
    const opened = await tunnel.open(route, (change) => {
      if (current !== generation || !connection) return;
      if (change.kind === "online") state = { kind: "online", url: connection.url };
      else if (change.kind === "reconnecting")
        state = { kind: "reconnecting", url: connection.url };
      else {
        connection = null;
        retry(
          current,
          route,
          "The tunnel stopped unexpectedly. Retrying; members cannot reach this host meanwhile.",
        );
      }
    });
    if (current !== generation) {
      if (opened.ok) await opened.value.close();
      return;
    }
    if (!opened.ok) return retry(current, route, opened.error.message);
    failures = 0;
    connection = opened.value;
    state = { kind: "online", url: opened.value.url };
  }

  const status = (): LedgerResult<HostRemoteStatus> => {
    const settings = store.read();
    return settings.ok
      ? LedgerResult.ok({ ...settings.value, state, notice: hostRemoteNotice })
      : settings;
  };

  async function start(accept: boolean): Promise<LedgerResult<HostRemoteStatus>> {
    const settings = store.read();
    if (!settings.ok) return settings;
    if (!settings.value.consented && !accept)
      return LedgerResult.error(
        "invalid_input",
        "Accept the remote-access notice before hosting. Hosting stays off.",
      );
    const next: HostRemoteSettings = {
      consented: true,
      enabled: true,
      route: settings.value.route ?? randomRoute(),
    };
    const written = store.write(next);
    if (!written.ok) return written;
    if (state.kind === "off" && next.route) {
      failures = 0;
      void connect(++generation, next.route);
    }
    return status();
  }

  return {
    status,
    /** Enables hosting; the first time it requires `accept` for `hostRemoteNotice`. Connecting continues in the background. */
    start,
    /** Disables hosting and closes the tunnel; consent and the route are kept. */
    async stop(): Promise<LedgerResult<HostRemoteStatus>> {
      const settings = store.read();
      if (!settings.ok) return settings;
      const written = store.write({ ...settings.value, enabled: false });
      if (!written.ok) return written;
      await disconnect();
      state = { kind: "off" };
      return status();
    },
    /**
     * At service start: hosting resumes only if the owner turned it on and left it enabled. It is off until then,
     * a first launch included (ghost-tv owner decision 18: network-facing pieces stay closed until opted in).
     */
    async resume(): Promise<LedgerResult<void>> {
      const settings = store.read();
      if (!settings.ok) return settings;
      if (settings.value.enabled && settings.value.route && state.kind === "off")
        void connect(++generation, settings.value.route);
      return LedgerResult.ok(undefined);
    },
    /** The public invite link while online; null otherwise. */
    inviteUrl(code: string): string | null {
      return state.kind === "online" || state.kind === "reconnecting"
        ? `${state.url}/invite/${code}`
        : null;
    },
    /** Shutdown: closes the tunnel without changing the saved settings. */
    async close(): Promise<void> {
      await disconnect();
      state = { kind: "off" };
    },
  };
}

export type HostRemote = ReturnType<typeof createHostRemote>;
