import { describe, expect, it } from "bun:test";
import type { SecretBox } from "../host/host-workspaces.ts";
import { LedgerResult } from "../ledger-result.ts";
import { ObsConnection } from "./obs-connection.ts";
import type { ObsConnectionInput, ObsStoredConnection, ObsTarget } from "./obs-connection.ts";
import type { ObsStats, ObsStreamStatus } from "./obs-health.ts";
import { createObsMonitor, obsPollMs, obsRetryMs, obsWatchMs } from "./obs-monitor.ts";
import type { ObsClosed, ObsCommand, ObsConnectResult, ObsEvent, ObsReply } from "./obs-monitor.ts";

const stats: ObsStats = {
  cpuUsage: 10,
  memoryUsage: 400,
  activeFps: 60,
  averageFrameRenderTime: 1,
  renderSkippedFrames: 0,
  renderTotalFrames: 100,
  outputSkippedFrames: 0,
  outputTotalFrames: 100,
};

/** Reversible stand-in for the keyring box; the context must match, like AES-GCM's authenticated data. */
const box: SecretBox = {
  seal: async (context, text) =>
    LedgerResult.ok({
      nonce: "ab".repeat(12),
      ciphertext: Buffer.from(`${context}|${text}`).toString("hex"),
    }),
  open: async (context, sealed) => {
    const [sealedContext, text] = Buffer.from(sealed.ciphertext, "hex").toString().split("|");
    return sealedContext === context && text !== undefined
      ? LedgerResult.ok(text)
      : LedgerResult.error("storage_unavailable", "Cannot open.");
  },
};

const flush = async () => {
  for (let turn = 0; turn < 10; turn++) await Promise.resolve();
};

function fixture(initial: ObsStoredConnection = ObsConnection.initial) {
  let now = 1_000_000;
  let saved = initial;
  const timers: { at: number; run: () => void; live: boolean }[] = [];
  const attempts: ObsTarget[] = [];
  const commands: ObsCommand[] = [];
  const outcomes: (ObsConnectResult["kind"] | "connected")[] = [];
  let commandReply: ObsReply<void> = { kind: "ok", value: undefined };
  const stream = {
    outputActive: true,
    outputReconnecting: false,
    outputTimecode: "00:00:10.000",
    outputDuration: 10_000,
    outputCongestion: 0,
    outputBytes: 0,
    outputSkippedFrames: 0,
    outputTotalFrames: 600,
  } satisfies ObsStreamStatus;
  let reads = 0;
  let program = "Gameplay";
  let handlers: {
    onEvent: (event: ObsEvent) => void;
    onClosed: (closed: ObsClosed) => void;
  } | null = null;
  let closedSessions = 0;
  const monitor = createObsMonitor({
    store: {
      read: () => LedgerResult.ok(saved),
      write: (next) => {
        saved = next;
        return LedgerResult.ok(undefined);
      },
    },
    box,
    connector: {
      connect: async (target, events) => {
        attempts.push(target);
        handlers = events;
        const kind = outcomes.shift() ?? "connected";
        if (kind === "auth_failed") return { kind, message: "Wrong password." };
        if (kind === "unreachable") return { kind, message: "OBS is not running." };
        if (kind === "rejected") return { kind, message: "Kicked." };
        return {
          kind: "connected",
          session: {
            obsVersion: "31.0.2",
            streamStatus: async () => {
              reads++;
              return { kind: "ok", value: { ...stream } };
            },
            stats: async () => ({ kind: "ok", value: stats }),
            programScene: async () => ({ kind: "ok", value: program }),
            scenes: async () => ({
              kind: "ok",
              value: { current: "Gameplay", names: ["Starting", "Gameplay", "BRB"] },
            }),
            command: async (command) => {
              commands.push(command);
              if (command.kind === "set_scene" && commandReply.kind === "ok")
                program = command.sceneName;
              return commandReply;
            },
            close: () => {
              closedSessions++;
            },
          },
        };
      },
    },
    now: () => now,
    schedule: (run, ms) => {
      const timer = { at: now + ms, run, live: true };
      timers.push(timer);
      return () => {
        timer.live = false;
      };
    },
  });
  return {
    monitor,
    attempts,
    commands,
    stream,
    outcomes,
    saved: () => saved,
    reads: () => reads,
    closedSessions: () => closedSessions,
    handlers: () => handlers,
    replyWith: (reply: ObsReply<void>) => {
      commandReply = reply;
    },
    pendingTimers: () => timers.filter((timer) => timer.live).length,
    async advance(ms: number) {
      const until = now + ms;
      for (;;) {
        const due = timers
          .filter((timer) => timer.live && timer.at <= until)
          .toSorted((a, b) => a.at - b.at)[0];
        if (!due) break;
        due.live = false;
        now = due.at;
        due.run();
        await flush();
      }
      now = until;
    },
  };
}

const enabled = (
  password: ObsConnectionInput["password"] = { kind: "keep" },
): ObsConnectionInput => ({
  enabled: true,
  host: "127.0.0.1",
  port: 4455,
  password,
});

describe("connection settings", () => {
  it("seals a new password, never returns it, and keeps it on later saves", async () => {
    const f = fixture();
    const settings = await f.monitor.configure(enabled({ kind: "set", value: "hunter2" }));
    expect(settings).toEqual({
      ok: true,
      value: { enabled: true, host: "127.0.0.1", port: 4455, hasPassword: true },
    });
    expect(JSON.stringify(f.saved())).not.toContain("hunter2");
    await flush();
    expect(f.attempts.at(-1)?.password).toBe("hunter2");
    await f.monitor.configure({ ...enabled(), port: 4456 });
    await flush();
    expect(f.attempts.at(-1)).toEqual({ host: "127.0.0.1", port: 4456, password: "hunter2" });
    await f.monitor.configure(enabled({ kind: "clear" }));
    expect(f.saved().password).toBeNull();
  });

  it("rejects a public host without saving", async () => {
    const f = fixture();
    expect(await f.monitor.configure({ ...enabled(), host: "obs.example.com" })).toMatchObject({
      ok: false,
      error: { code: "invalid_input" },
    });
    expect(f.saved()).toEqual(ObsConnection.initial);
  });

  it("tests the entered settings once without touching the running connection", async () => {
    const f = fixture();
    f.outcomes.push("auth_failed");
    expect(await f.monitor.test(enabled({ kind: "set", value: "nope" }))).toEqual({
      ok: true,
      value: { kind: "auth_failed", message: "Wrong password." },
    });
    expect(await f.monitor.test(enabled())).toMatchObject({
      ok: true,
      value: { kind: "connected" },
    });
    expect(f.saved()).toEqual(ObsConnection.initial);
    expect((await f.monitor.status()).connection).toEqual({ kind: "off" });
  });
});

describe("connection lifecycle", () => {
  it("retries an unreachable OBS with growing delays, and connects when it comes up", async () => {
    const f = fixture();
    f.outcomes.push("unreachable", "unreachable");
    await f.monitor.configure(enabled());
    await flush();
    expect((await f.monitor.status()).connection).toMatchObject({
      kind: "unreachable",
      address: "127.0.0.1:4455",
      message: "OBS is not running.",
    });
    await f.advance(obsRetryMs[0]);
    expect(f.attempts).toHaveLength(2);
    await f.advance(obsRetryMs[1] - 1);
    expect(f.attempts).toHaveLength(2);
    await f.advance(1);
    expect(f.attempts).toHaveLength(3);
    expect((await f.monitor.status()).connection).toEqual({
      kind: "connected",
      address: "127.0.0.1:4455",
      obsVersion: "31.0.2",
    });
  });

  it("does not retry a refused password", async () => {
    const f = fixture();
    f.outcomes.push("auth_failed");
    await f.monitor.configure(enabled({ kind: "set", value: "wrong" }));
    await flush();
    await f.advance(60_000);
    expect(f.attempts).toHaveLength(1);
    expect((await f.monitor.status()).connection).toMatchObject({ kind: "auth_failed" });
  });

  it("reconnects after OBS closes, but not after a kick", async () => {
    const f = fixture();
    await f.monitor.configure(enabled());
    await flush();
    f.handlers()?.onClosed({ kind: "lost", message: "Lost the connection." });
    expect((await f.monitor.status()).connection).toMatchObject({ kind: "unreachable" });
    await f.advance(obsRetryMs[0]);
    expect(f.attempts).toHaveLength(2);
    f.handlers()?.onClosed({ kind: "rejected", message: "Kicked." });
    await f.advance(60_000);
    expect(f.attempts).toHaveLength(2);
    expect((await f.monitor.status()).connection).toMatchObject({
      kind: "unreachable",
      retryAt: null,
    });
  });

  it("disconnects when disabled", async () => {
    const f = fixture();
    await f.monitor.configure(enabled());
    await flush();
    await f.monitor.configure({ ...enabled(), enabled: false });
    expect(f.closedSessions()).toBe(1);
    expect(await f.monitor.status()).toMatchObject({ connection: { kind: "off" }, stream: null });
    expect(f.pendingTimers()).toBe(0);
  });
});

describe("polling", () => {
  it("polls only while a client watches and computes bitrate from byte deltas", async () => {
    const f = fixture({ ...ObsConnection.initial, enabled: true });
    f.monitor.start();
    await flush();
    await f.advance(obsPollMs * 5);
    expect(f.reads()).toBe(0);
    const first = await f.monitor.status();
    expect(f.reads()).toBe(1);
    expect(first.stream).toMatchObject({ live: true, bitrate: "—" });
    expect(first.scenes).toEqual(["Starting", "Gameplay", "BRB"]);
    expect(first.currentScene).toBe("Gameplay");
    f.stream.outputBytes = 1_500_000;
    await f.advance(obsPollMs);
    const second = await f.monitor.status();
    expect(second.stream).toMatchObject({ bitrateKbps: 6_000, bitrate: "6,000 kbps" });
    expect(second.bitrateHistory).toEqual([6_000]);
    // Nobody asks for a while: polling stops.
    const reads = f.reads();
    await f.advance(obsWatchMs + obsPollMs * 3);
    expect(f.reads()).toBeLessThanOrEqual(reads + Math.ceil(obsWatchMs / obsPollMs));
    const quiet = f.reads();
    await f.advance(obsPollMs * 10);
    expect(f.reads()).toBe(quiet);
  });

  it("keeps the last 60 readings", async () => {
    const f = fixture({ ...ObsConnection.initial, enabled: true });
    f.monitor.start();
    await flush();
    await f.monitor.status();
    for (let poll = 0; poll < 80; poll++) {
      f.stream.outputBytes += 250_000 * (poll + 1);
      await f.advance(obsPollMs);
      await f.monitor.status();
    }
    const view = await f.monitor.status();
    expect(view.bitrateHistory).toHaveLength(60);
    expect(view.bitrateHistory.at(-1)).toBe(80_000);
  });

  it("follows scene events and pauses during a scene-collection change", async () => {
    const f = fixture({ ...ObsConnection.initial, enabled: true });
    f.monitor.start();
    await flush();
    await f.monitor.status();
    f.handlers()?.onEvent({ kind: "program_scene", sceneName: "BRB" });
    expect((await f.monitor.status()).currentScene).toBe("BRB");
    f.handlers()?.onEvent({ kind: "collection_changing" });
    const reads = f.reads();
    await f.advance(obsPollMs * 3);
    await f.monitor.status();
    expect(f.reads()).toBe(reads);
    f.handlers()?.onEvent({ kind: "collection_changed" });
    await f.advance(obsPollMs);
    expect(f.reads()).toBe(reads + 1);
  });
});

describe("commands", () => {
  it("refuses to send while disconnected", async () => {
    const f = fixture();
    expect(await f.monitor.command({ kind: "start_stream" })).toMatchObject({
      ok: false,
      error: { message: expect.stringContaining("nothing was sent") },
    });
    expect(f.commands).toEqual([]);
  });

  it("sends each command once and reports an unanswered one as uncertain", async () => {
    const f = fixture({ ...ObsConnection.initial, enabled: true });
    f.monitor.start();
    await flush();
    const switched = await f.monitor.command({ kind: "set_scene", sceneName: "BRB" });
    expect(switched).toMatchObject({ ok: true, value: { currentScene: "BRB" } });
    f.replyWith({ kind: "uncertain", message: "OBS did not answer StopStream within 10 seconds." });
    expect(await f.monitor.command({ kind: "stop_stream", confirmed: true })).toMatchObject({
      ok: false,
      error: { message: expect.stringContaining("check OBS before trying again") },
    });
    f.replyWith({ kind: "failed", message: "The stream output is already running." });
    expect(await f.monitor.command({ kind: "start_stream" })).toMatchObject({
      ok: false,
      error: { message: expect.stringContaining("Nothing changed") },
    });
    await f.advance(60_000);
    expect(f.commands).toEqual([
      { kind: "set_scene", sceneName: "BRB" },
      { kind: "stop_stream", confirmed: true },
      { kind: "start_stream" },
    ]);
  });
});
