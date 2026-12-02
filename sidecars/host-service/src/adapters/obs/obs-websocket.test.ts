import { describe, expect, it } from "bun:test";
import { createHash } from "node:crypto";
import { z } from "zod";
import type {
  ObsConnectResult,
  ObsEvent,
  ObsClosed,
} from "@ghost-stream/domain/obs/obs-monitor.ts";
import { createObsWebSocketConnector, obsAuthentication } from "./obs-websocket";
import type { ObsSocketFactory, ObsSocketHandlers } from "./obs-websocket";

const sha = (text: string) => createHash("sha256").update(text).digest("base64");
const salt = "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=";
const challenge = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";

const frameSchema = z.object({
  op: z.number(),
  d: z.object({
    requestType: z.string().optional(),
    requestId: z.string().optional(),
    requestData: z.object({ sceneName: z.string() }).optional(),
    rpcVersion: z.number().optional(),
    eventSubscriptions: z.number().optional(),
    authentication: z.string().optional(),
  }),
});
type Frame = z.infer<typeof frameSchema>;
/** What the fake server sends. */
type Json = string | number | boolean | null | readonly Json[] | { readonly [key: string]: Json };
type JsonObject = { readonly [key: string]: Json };

type Reply =
  | { readonly kind: "ok"; readonly data?: JsonObject }
  | { readonly kind: "error"; readonly code: number; readonly comment: string }
  | { readonly kind: "silent" };

/** Runs scheduled work when told to, so timeouts are deterministic. */
function manualSchedule() {
  const tasks: { run: () => void; live: boolean }[] = [];
  return {
    schedule: (run: () => void) => {
      const task = { run, live: true };
      tasks.push(task);
      return () => {
        task.live = false;
      };
    },
    fire() {
      for (const task of tasks.splice(0)) if (task.live) task.run();
    },
  };
}

/** A scripted obs-websocket server behind the socket seam. */
function fakeObs(options: {
  readonly password: string | null;
  readonly reachable?: boolean;
  readonly replies?: Readonly<Record<string, Reply>>;
}) {
  const sent: Frame[] = [];
  const raw: string[] = [];
  let client: ObsSocketHandlers | null = null;
  const server = (message: Json) => client?.message(JSON.stringify(message));
  const factory: ObsSocketFactory = (url, handlers) => {
    expect(url).toBe("ws://127.0.0.1:4455");
    client = handlers;
    queueMicrotask(() => {
      if (options.reachable === false) return handlers.close(1006);
      handlers.open();
      const hello = { obsStudioVersion: "31.0.2", obsWebSocketVersion: "5.5.4", rpcVersion: 1 };
      server({
        op: 0,
        d: options.password === null ? hello : { ...hello, authentication: { challenge, salt } },
      });
    });
    return {
      send(text) {
        raw.push(text);
        const frame = frameSchema.parse(JSON.parse(text));
        sent.push(frame);
        if (frame.op === 1) {
          const expected =
            options.password === null ? undefined : sha(sha(options.password + salt) + challenge);
          if (frame.d.authentication !== expected) return handlers.close(4009);
          return server({ op: 2, d: { negotiatedRpcVersion: 1 } });
        }
        const type = frame.d.requestType ?? "";
        const reply = options.replies?.[type] ?? { kind: "ok" };
        if (reply.kind === "silent") return;
        const answer = { requestType: type, requestId: frame.d.requestId ?? "" };
        server({
          op: 7,
          d:
            reply.kind === "ok"
              ? {
                  ...answer,
                  requestStatus: { result: true, code: 100 },
                  responseData: reply.data ?? {},
                }
              : {
                  ...answer,
                  requestStatus: { result: false, code: reply.code, comment: reply.comment },
                },
        });
      },
      close() {
        queueMicrotask(() => handlers.close(1000));
      },
    };
  };
  return {
    factory,
    sent,
    raw,
    event: (eventType: string, eventData: JsonObject) =>
      server({ op: 5, d: { eventType, eventIntent: 4, eventData } }),
    drop: (code: number) => client?.close(code),
  };
}

/** A port that accepts the connection and never says anything. */
const silent: ObsSocketFactory = () => ({ send: () => {}, close: () => {} });

const target = (password: string | null) => ({ host: "127.0.0.1", port: 4455, password });

async function connect(
  obs: ReturnType<typeof fakeObs>,
  password: string | null,
  timers = manualSchedule(),
) {
  const events: ObsEvent[] = [];
  const closed: ObsClosed[] = [];
  const connector = createObsWebSocketConnector({ socket: obs.factory, schedule: timers.schedule });
  const result: ObsConnectResult = await connector.connect(target(password), {
    onEvent: (event) => events.push(event),
    onClosed: (reason) => closed.push(reason),
  });
  return { result, events, closed, timers };
}

describe("obs-websocket handshake", () => {
  it("answers the challenge with the documented SHA-256 construction and never sends the password", async () => {
    const obs = fakeObs({ password: "supersecretpassword" });
    const { result } = await connect(obs, "supersecretpassword");
    expect(result.kind).toBe("connected");
    if (result.kind === "connected") expect(result.session.obsVersion).toBe("31.0.2");
    const identify = obs.sent[0];
    expect(identify?.op).toBe(1);
    expect(identify?.d.rpcVersion).toBe(1);
    expect(identify?.d.eventSubscriptions).toBe(1 | 2 | 4 | 64);
    expect(identify?.d.authentication).toBe(
      obsAuthentication("supersecretpassword", salt, challenge),
    );
    expect(obs.raw.join("")).not.toContain("supersecretpassword");
  });

  it("reports a wrong password as an authentication failure", async () => {
    const { result } = await connect(fakeObs({ password: "right" }), "wrong");
    expect(result).toMatchObject({ kind: "auth_failed" });
    if (result.kind === "auth_failed") expect(result.message).toContain("rejected the password");
  });

  it("asks for a password OBS requires without sending an Identify", async () => {
    const obs = fakeObs({ password: "right" });
    const { result } = await connect(obs, null);
    expect(result).toMatchObject({ kind: "auth_failed" });
    if (result.kind === "auth_failed") expect(result.message).toContain("asks for a password");
    expect(obs.sent).toEqual([]);
  });

  it("connects without authentication when OBS has none", async () => {
    const obs = fakeObs({ password: null });
    const { result } = await connect(obs, null);
    expect(result.kind).toBe("connected");
    expect(obs.sent[0]?.d.authentication).toBeUndefined();
  });

  it("reports a closed port as unreachable", async () => {
    const { result } = await connect(fakeObs({ password: null, reachable: false }), null);
    expect(result).toMatchObject({ kind: "unreachable" });
    if (result.kind === "unreachable") expect(result.message).toContain("Could not reach OBS");
  });

  it("gives up when nothing answers in time", async () => {
    const timers = manualSchedule();
    const connector = createObsWebSocketConnector({ socket: silent, schedule: timers.schedule });
    const pending = connector.connect(target(null), { onEvent: () => {}, onClosed: () => {} });
    timers.fire();
    expect(await pending).toMatchObject({ kind: "unreachable" });
  });
});

describe("obs-websocket session", () => {
  it("parses reads and lists scenes in OBS's top-down order", async () => {
    const obs = fakeObs({
      password: null,
      replies: {
        GetStreamStatus: {
          kind: "ok",
          data: {
            outputActive: true,
            outputReconnecting: false,
            outputTimecode: "00:10:00.000",
            outputDuration: 600_000,
            outputCongestion: 0,
            outputBytes: 450_000_000,
            outputSkippedFrames: 3,
            outputTotalFrames: 36_000,
          },
        },
        GetSceneList: {
          kind: "ok",
          data: {
            currentProgramSceneName: "Gameplay",
            scenes: [
              { sceneIndex: 0, sceneName: "Ending", sceneUuid: "c" },
              { sceneIndex: 2, sceneName: "Starting", sceneUuid: "a" },
              { sceneIndex: 1, sceneName: "Gameplay", sceneUuid: "b" },
            ],
          },
        },
      },
    });
    const { result } = await connect(obs, null);
    if (result.kind !== "connected") throw new Error("not connected");
    expect(await result.session.streamStatus()).toMatchObject({
      kind: "ok",
      value: { outputActive: true, outputBytes: 450_000_000 },
    });
    expect(await result.session.scenes()).toEqual({
      kind: "ok",
      value: { current: "Gameplay", names: ["Starting", "Gameplay", "Ending"] },
    });
  });

  it("separates refused commands from unanswered ones", async () => {
    const obs = fakeObs({
      password: null,
      replies: {
        StartStream: { kind: "error", code: 500, comment: "The stream output is already running" },
        StopStream: { kind: "silent" },
      },
    });
    const { result, timers } = await connect(obs, null);
    if (result.kind !== "connected") throw new Error("not connected");
    expect(await result.session.command({ kind: "set_scene", sceneName: "BRB" })).toEqual({
      kind: "ok",
      value: undefined,
    });
    expect(obs.sent.at(-1)?.d).toMatchObject({
      requestType: "SetCurrentProgramScene",
      requestData: { sceneName: "BRB" },
    });
    expect(await result.session.command({ kind: "start_stream" })).toEqual({
      kind: "failed",
      message: "The stream output is already running.",
    });
    const stopping = result.session.command({ kind: "stop_stream", confirmed: true });
    timers.fire();
    expect(await stopping).toMatchObject({ kind: "uncertain" });
    expect(obs.sent.filter((frame) => frame.d.requestType === "StopStream")).toHaveLength(1);
  });

  it("settles a request in flight as uncertain when the connection drops", async () => {
    const obs = fakeObs({ password: null, replies: { StopStream: { kind: "silent" } } });
    const { result, closed } = await connect(obs, null);
    if (result.kind !== "connected") throw new Error("not connected");
    const stopping = result.session.command({ kind: "stop_stream", confirmed: true });
    obs.drop(1006);
    expect(await stopping).toMatchObject({ kind: "uncertain" });
    expect(closed).toEqual([{ kind: "lost", message: expect.stringContaining("reconnecting") }]);
  });

  it("forwards subscribed events and reports a kick as final", async () => {
    const obs = fakeObs({ password: null });
    const { result, events, closed } = await connect(obs, null);
    if (result.kind !== "connected") throw new Error("not connected");
    obs.event("CurrentProgramSceneChanged", { sceneName: "BRB", sceneUuid: "x" });
    obs.event("StreamStateChanged", {
      outputActive: true,
      outputState: "OBS_WEBSOCKET_OUTPUT_STARTED",
    });
    obs.event("InputMuteStateChanged", { inputName: "Mic", inputMuted: true });
    expect(events).toEqual([
      { kind: "program_scene", sceneName: "BRB" },
      { kind: "stream_state", active: true },
    ]);
    obs.drop(4011);
    expect(closed).toMatchObject([{ kind: "rejected" }]);
  });
});
