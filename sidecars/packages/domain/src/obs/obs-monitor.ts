import { z } from "zod";
import type { SecretBox } from "../host/host-workspaces.ts";
import { LedgerResult } from "../ledger-result.ts";
import { ObsConnection, obsAddress, parseObsHost } from "./obs-connection.ts";
import type {
  ObsConnectionInput,
  ObsConnectionSettings,
  ObsConnectionStore,
  ObsStoredConnection,
  ObsTarget,
} from "./obs-connection.ts";
import { ObsHealthView, obsStreamViewSchema } from "./obs-health.ts";
import type { ObsSample, ObsStats, ObsStreamStatus } from "./obs-health.ts";

/** A request OBS answered (`ok`/`failed`, so it certainly did or did not apply), or one with no answer. */
export type ObsReply<T> =
  | { readonly kind: "ok"; readonly value: T }
  | { readonly kind: "failed"; readonly message: string }
  | { readonly kind: "uncertain"; readonly message: string };

export type ObsScenes = {
  readonly current: string | null;
  /** In OBS's own order, top of the Scenes dock first. */
  readonly names: readonly string[];
};

/** What the service tells OBS to do; each is sent once and never retried automatically. */
export const obsCommandSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("start_stream") }),
  /** Stopping ends the broadcast, so the client must have asked the owner first. */
  z.object({ kind: z.literal("stop_stream"), confirmed: z.literal(true) }),
  z.object({ kind: z.literal("set_scene"), sceneName: z.string().min(1).max(512) }),
]);
export type ObsCommand = z.infer<typeof obsCommandSchema>;

/** Events the monitor reacts to, parsed by the adapter. */
export type ObsEvent =
  | { readonly kind: "program_scene"; readonly sceneName: string }
  | { readonly kind: "scenes_changed" }
  | { readonly kind: "stream_state"; readonly active: boolean }
  /** Requests during a scene-collection change are undefined behaviour in OBS; polling pauses until it ends. */
  | { readonly kind: "collection_changing" }
  | { readonly kind: "collection_changed" };

/** Why an identified session ended: `lost` is worth reconnecting to; the others need the owner. */
export type ObsClosed = {
  readonly kind: "lost" | "auth_failed" | "rejected";
  readonly message: string;
};

export type ObsSession = {
  readonly obsVersion: string;
  streamStatus(): Promise<ObsReply<ObsStreamStatus>>;
  stats(): Promise<ObsReply<ObsStats>>;
  scenes(): Promise<ObsReply<ObsScenes>>;
  programScene(): Promise<ObsReply<string>>;
  command(command: ObsCommand): Promise<ObsReply<void>>;
  close(): void;
};

export type ObsConnectResult =
  | { readonly kind: "connected"; readonly session: ObsSession }
  | { readonly kind: "auth_failed"; readonly message: string }
  | { readonly kind: "unreachable"; readonly message: string }
  /** OBS refused this client for good (unsupported protocol, kicked); retrying would repeat it. */
  | { readonly kind: "rejected"; readonly message: string };

export type ObsConnector = {
  connect(
    target: ObsTarget,
    handlers: {
      readonly onEvent: (event: ObsEvent) => void;
      readonly onClosed: (closed: ObsClosed) => void;
    },
  ): Promise<ObsConnectResult>;
};

const address = z.string();
export const obsConnectionStateSchema = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("off") }),
  z.object({ kind: z.literal("connecting"), address }),
  z.object({ kind: z.literal("connected"), address, obsVersion: z.string() }),
  z.object({ kind: z.literal("auth_failed"), address, message: z.string() }),
  z.object({
    kind: z.literal("unreachable"),
    address,
    message: z.string(),
    /** The next automatic attempt; `null` when OBS refused this client and only saving again retries. */
    retryAt: z.iso.datetime().nullable(),
  }),
]);
export type ObsConnectionState = z.infer<typeof obsConnectionStateSchema>;

/** `GET /api/obs/status`. */
export const obsStatusViewSchema = z.object({
  connection: obsConnectionStateSchema,
  /** The latest poll; `null` until one arrives while connected. */
  stream: obsStreamViewSchema.nullable(),
  currentScene: z.string().nullable(),
  scenes: z.array(z.string()),
  /** Bitrate readings in kbps, oldest first. */
  bitrateHistory: z.array(z.number().nonnegative()),
});
export type ObsStatusView = z.infer<typeof obsStatusViewSchema>;

/** `POST /api/obs/connection/test`: one attempt with the entered settings; nothing is saved. */
export const obsTestResultSchema = z.object({
  kind: z.enum(["connected", "auth_failed", "unreachable"]),
  message: z.string(),
});
export type ObsTestResult = z.infer<typeof obsTestResultSchema>;

/** Delays between attempts while OBS cannot be reached; the last one repeats. */
export const obsRetryMs = [1_000, 2_000, 5_000, 10_000, 30_000] as const;
/** How often OBS is polled while a client is watching. */
export const obsPollMs = 2_000;
/** A client that has not asked for the status this long is no longer watching. */
export const obsWatchMs = 10_000;

const passwordContext = "obs-websocket-password";

export type ObsMonitor = ReturnType<typeof createObsMonitor>;

/**
 * One connection to OBS's WebSocket server while enabled: reconnects with backoff, polls stream health only while a
 * client watches, and sends the owner's commands once. Each (re)configuration gets a generation; anything from an
 * older one is discarded.
 */
export function createObsMonitor(dependencies: {
  readonly store: ObsConnectionStore;
  readonly box: SecretBox;
  readonly connector: ObsConnector;
  /** Milliseconds; used for bitrate, retries and watching. */
  readonly now: () => number;
  /** Runs `run` after `ms`; returns a cancel function. */
  readonly schedule: (run: () => void, ms: number) => () => void;
}) {
  const { store, box, connector, now, schedule } = dependencies;
  let state: ObsConnectionState = { kind: "off" };
  let session: ObsSession | null = null;
  let generation = 0;
  let failures = 0;
  let cancelTimer: (() => void) | null = null;
  let watchedAt = Number.NEGATIVE_INFINITY;
  let polling: Promise<void> | null = null;
  let paused = false;
  let sample: ObsSample | null = null;
  let kbps: number | null = null;
  let history: readonly number[] = [];
  let scenes: ObsScenes = { current: null, names: [] };

  const clearTimer = () => {
    cancelTimer?.();
    cancelTimer = null;
  };

  const reset = () => {
    sample = null;
    kbps = null;
    history = [];
    scenes = { current: null, names: [] };
    paused = false;
  };

  const disconnect = () => {
    generation++;
    clearTimer();
    const open = session;
    session = null;
    open?.close();
    reset();
  };

  async function password(stored: ObsStoredConnection): Promise<LedgerResult<string | null>> {
    return stored.password === null
      ? LedgerResult.ok(null)
      : box.open(passwordContext, stored.password);
  }

  function retry(current: number, stored: ObsStoredConnection, message: string) {
    const delay = obsRetryMs[Math.min(failures, obsRetryMs.length - 1)] ?? 30_000;
    failures++;
    state = {
      kind: "unreachable",
      address: obsAddress(stored.host, stored.port),
      message,
      retryAt: new Date(now() + delay).toISOString(),
    };
    cancelTimer = schedule(() => {
      cancelTimer = null;
      if (current === generation) void connect(current, stored);
    }, delay);
  }

  const watched = () => now() - watchedAt <= obsWatchMs;

  function poll(current: number): Promise<void> {
    if (polling) return polling;
    const open = session;
    if (!open || paused) return Promise.resolve();
    polling = (async () => {
      const [stream, stats, program] = await Promise.all([
        open.streamStatus(),
        open.stats(),
        open.programScene(),
      ]);
      if (current !== generation) return;
      if (program.kind === "ok") scenes = { ...scenes, current: program.value };
      if (stream.kind !== "ok" || stats.kind !== "ok") return;
      const next: ObsSample = { at: now(), stream: stream.value, stats: stats.value };
      // A new broadcast starts a new graph.
      if (next.stream.outputActive && !sample?.stream.outputActive) history = [];
      kbps = ObsHealthView.bitrate(sample, next);
      if (kbps !== null) history = ObsHealthView.record(history, kbps);
      sample = next;
    })().finally(() => {
      polling = null;
    });
    return polling;
  }

  function tick(current: number) {
    cancelTimer = schedule(() => {
      cancelTimer = null;
      if (current !== generation) return;
      if (watched()) void poll(current);
      tick(current);
    }, obsPollMs);
  }

  async function loadScenes(current: number) {
    const open = session;
    if (!open) return;
    const listed = await open.scenes();
    if (current === generation && listed.kind === "ok") scenes = listed.value;
  }

  function onEvent(current: number, event: ObsEvent) {
    if (current !== generation) return;
    switch (event.kind) {
      case "program_scene":
        scenes = { ...scenes, current: event.sceneName };
        return;
      case "scenes_changed":
        void loadScenes(current);
        return;
      case "stream_state":
        if (watched()) void poll(current);
        return;
      case "collection_changing":
        paused = true;
        return;
      case "collection_changed":
        paused = false;
        void loadScenes(current);
        return;
    }
  }

  function onClosed(current: number, stored: ObsStoredConnection, closed: ObsClosed) {
    if (current !== generation) return;
    session = null;
    clearTimer();
    reset();
    const where = obsAddress(stored.host, stored.port);
    if (closed.kind === "auth_failed")
      state = { kind: "auth_failed", address: where, message: closed.message };
    else if (closed.kind === "rejected")
      state = { kind: "unreachable", address: where, message: closed.message, retryAt: null };
    else retry(current, stored, closed.message);
  }

  async function connect(current: number, stored: ObsStoredConnection): Promise<void> {
    const where = obsAddress(stored.host, stored.port);
    state = { kind: "connecting", address: where };
    const secret = await password(stored);
    if (current !== generation) return;
    if (!secret.ok) {
      state = { kind: "auth_failed", address: where, message: secret.error.message };
      return;
    }
    const result = await connector.connect(
      { host: stored.host, port: stored.port, password: secret.value },
      {
        onEvent: (event) => onEvent(current, event),
        onClosed: (closed) => onClosed(current, stored, closed),
      },
    );
    if (current !== generation) {
      if (result.kind === "connected") result.session.close();
      return;
    }
    switch (result.kind) {
      case "connected":
        failures = 0;
        session = result.session;
        state = { kind: "connected", address: where, obsVersion: result.session.obsVersion };
        await loadScenes(current);
        if (current !== generation) return;
        if (watched()) await poll(current);
        if (current === generation && session) tick(current);
        return;
      case "auth_failed":
        state = { kind: "auth_failed", address: where, message: result.message };
        return;
      case "rejected":
        state = { kind: "unreachable", address: where, message: result.message, retryAt: null };
        return;
      case "unreachable":
        retry(current, stored, result.message);
        return;
    }
  }

  function restart(stored: ObsStoredConnection) {
    disconnect();
    failures = 0;
    state = { kind: "off" };
    if (stored.enabled) void connect(generation, stored);
  }

  const view = (): ObsStatusView => ({
    connection: state,
    stream: session && sample ? ObsHealthView.view(sample, kbps) : null,
    currentScene: session ? scenes.current : null,
    scenes: session ? [...scenes.names] : [],
    bitrateHistory: session ? [...history] : [],
  });

  async function resolveTarget(
    input: ObsConnectionInput,
  ): Promise<
    LedgerResult<{ readonly host: string; readonly password: ObsStoredConnection["password"] }>
  > {
    const host = parseObsHost(input.host);
    if (!host.ok) return host;
    const stored = store.read();
    if (!stored.ok) return stored;
    switch (input.password.kind) {
      case "keep":
        return LedgerResult.ok({ host: host.value, password: stored.value.password });
      case "clear":
        return LedgerResult.ok({ host: host.value, password: null });
      case "set": {
        const sealed = await box.seal(passwordContext, input.password.value);
        return sealed.ok ? LedgerResult.ok({ host: host.value, password: sealed.value }) : sealed;
      }
    }
  }

  return {
    /** Connects on service start when the saved settings are enabled. */
    start(): LedgerResult<void> {
      const stored = store.read();
      if (!stored.ok) return stored;
      restart(stored.value);
      return LedgerResult.ok(undefined);
    },
    settings(): LedgerResult<ObsConnectionSettings> {
      const stored = store.read();
      return stored.ok ? LedgerResult.ok(ObsConnection.settings(stored.value)) : stored;
    },
    /** Saves the settings and reconnects with them (saving again is also how to retry after a refusal). */
    async configure(input: ObsConnectionInput): Promise<LedgerResult<ObsConnectionSettings>> {
      const resolved = await resolveTarget(input);
      if (!resolved.ok) return resolved;
      const next: ObsStoredConnection = {
        enabled: input.enabled,
        host: resolved.value.host,
        port: input.port,
        password: resolved.value.password,
      };
      const saved = store.write(next);
      if (!saved.ok) return saved;
      restart(next);
      return LedgerResult.ok(ObsConnection.settings(next));
    },
    /** One attempt with the entered settings (a kept password is the saved one); the running connection is untouched. */
    async test(input: ObsConnectionInput): Promise<LedgerResult<ObsTestResult>> {
      const resolved = await resolveTarget(input);
      if (!resolved.ok) return resolved;
      const secret =
        resolved.value.password === null
          ? LedgerResult.ok(null)
          : await box.open(passwordContext, resolved.value.password);
      if (!secret.ok) return secret;
      const result = await connector.connect(
        { host: resolved.value.host, port: input.port, password: secret.value },
        { onEvent: () => {}, onClosed: () => {} },
      );
      switch (result.kind) {
        case "connected":
          result.session.close();
          return LedgerResult.ok({
            kind: "connected",
            message: `Connected to OBS ${result.session.obsVersion} at ${obsAddress(resolved.value.host, input.port)}.`,
          });
        case "auth_failed":
          return LedgerResult.ok({ kind: "auth_failed", message: result.message });
        case "unreachable":
        case "rejected":
          return LedgerResult.ok({ kind: "unreachable", message: result.message });
      }
    },
    /** The current view; asking marks a client as watching, so polling runs (and starts now after a pause). */
    async status(): Promise<ObsStatusView> {
      const idle = !watched();
      watchedAt = now();
      if (idle && session) await poll(generation);
      return view();
    },
    async command(command: ObsCommand): Promise<LedgerResult<ObsStatusView>> {
      const open = session;
      if (!open)
        return LedgerResult.error(
          "request_failed",
          "OBS is not connected, so nothing was sent. Check the OBS connection, then try again.",
        );
      const current = generation;
      const reply = await open.command(command);
      if (reply.kind === "failed")
        return LedgerResult.error(
          "request_failed",
          `OBS refused: ${reply.message} Nothing changed.`,
        );
      if (reply.kind === "uncertain")
        return LedgerResult.error(
          "request_failed",
          `${reply.message} It may or may not have run; check OBS before trying again.`,
        );
      if (current === generation) {
        if (command.kind === "set_scene") scenes = { ...scenes, current: command.sceneName };
        await poll(current);
      }
      return LedgerResult.ok(view());
    },
    close() {
      disconnect();
      state = { kind: "off" };
    },
  };
}
