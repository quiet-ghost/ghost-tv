import { z } from "zod";
import { obsAddress } from "@ghost-stream/domain/obs/obs-connection.ts";
import type { ObsTarget } from "@ghost-stream/domain/obs/obs-connection.ts";
import type { ObsStats, ObsStreamStatus } from "@ghost-stream/domain/obs/obs-health.ts";
import type {
  ObsClosed,
  ObsCommand,
  ObsConnectResult,
  ObsConnector,
  ObsEvent,
  ObsReply,
  ObsScenes,
  ObsSession,
} from "@ghost-stream/domain/obs/obs-monitor.ts";

/**
 * obs-websocket 5 (OBS 28+), JSON over text frames:
 * https://github.com/obsproject/obs-websocket/blob/master/docs/generated/protocol.md
 * Hello (op 0) → Identify (op 1, SHA-256 challenge auth) → Identified (op 2); then Request (op 6) /
 * RequestResponse (op 7) matched by `requestId`, and Events (op 5) for the subscribed categories.
 */
const opcode = { hello: 0, identify: 1, identified: 2, event: 5, request: 6, response: 7 } as const;
/** General (ExitStarted), Config (scene collections), Scenes and Outputs. */
const eventSubscriptions = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 6);
const rpcVersion = 1;
const closeCode = {
  authenticationFailed: 4009,
  unsupportedRpcVersion: 4010,
  sessionInvalidated: 4011,
} as const;

/** The parts of a WebSocket the adapter uses; tests pass a scripted OBS. */
export type ObsSocket = {
  send(text: string): void;
  close(): void;
};
export type ObsSocketHandlers = {
  readonly open: () => void;
  /** A text frame; binary frames arrive as `null` (not part of the JSON protocol). */
  readonly message: (text: string | null) => void;
  readonly close: (code: number) => void;
};
export type ObsSocketFactory = (url: string, handlers: ObsSocketHandlers) => ObsSocket;

/** Bun's native WebSocket client with the JSON subprotocol. */
export const bunObsSocket: ObsSocketFactory = (url, handlers) => {
  const socket = new WebSocket(url, "obswebsocket.json");
  socket.addEventListener("open", () => handlers.open());
  socket.addEventListener("message", (event) => {
    const text = z.string().safeParse(event.data);
    handlers.message(text.success ? text.data : null);
  });
  socket.addEventListener("close", (event) => handlers.close(event.code));
  return {
    send: (text) => socket.send(text),
    close: () => socket.close(1000),
  };
};

const sceneEvent = z.object({ sceneName: z.string() });
const eventPayloadSchema = z.discriminatedUnion("eventType", [
  z.object({ eventType: z.literal("CurrentProgramSceneChanged"), eventData: sceneEvent }),
  z.object({ eventType: z.literal("SceneListChanged") }),
  z.object({ eventType: z.literal("SceneNameChanged") }),
  z.object({ eventType: z.literal("SceneCreated") }),
  z.object({ eventType: z.literal("SceneRemoved") }),
  z.object({
    eventType: z.literal("StreamStateChanged"),
    eventData: z.object({ outputActive: z.boolean() }),
  }),
  z.object({ eventType: z.literal("CurrentSceneCollectionChanging") }),
  z.object({ eventType: z.literal("CurrentSceneCollectionChanged") }),
]);
type ObsEventPayload = z.infer<typeof eventPayloadSchema>;

function toEvent(payload: ObsEventPayload): ObsEvent {
  switch (payload.eventType) {
    case "CurrentProgramSceneChanged":
      return { kind: "program_scene", sceneName: payload.eventData.sceneName };
    case "SceneListChanged":
    case "SceneNameChanged":
    case "SceneCreated":
    case "SceneRemoved":
      return { kind: "scenes_changed" };
    case "StreamStateChanged":
      return { kind: "stream_state", active: payload.eventData.outputActive };
    case "CurrentSceneCollectionChanging":
      return { kind: "collection_changing" };
    case "CurrentSceneCollectionChanged":
      return { kind: "collection_changed" };
  }
}

/** Every server message this client understands; anything else (other events) is ignored once identified. */
const messageSchema = z.discriminatedUnion("op", [
  z.object({
    op: z.literal(opcode.hello),
    d: z.object({
      obsStudioVersion: z.string(),
      rpcVersion: z.number().int(),
      authentication: z.object({ challenge: z.string(), salt: z.string() }).optional(),
    }),
  }),
  z.object({
    op: z.literal(opcode.identified),
    d: z.object({ negotiatedRpcVersion: z.number().int() }),
  }),
  z.object({
    op: z.literal(opcode.response),
    d: z.object({
      requestId: z.string(),
      requestStatus: z.object({
        result: z.boolean(),
        code: z.number().int(),
        comment: z.string().optional(),
      }),
      responseData: z.json().optional(),
    }),
  }),
  z.object({ op: z.literal(opcode.event), d: eventPayloadSchema.transform(toEvent) }),
]);
type ObsMessage = z.infer<typeof messageSchema>;

const jsonSchema = z.string().transform((text, context) => {
  try {
    return z.json().parse(JSON.parse(text));
  } catch {
    context.addIssue({ code: "custom", message: "OBS sent a frame that is not JSON." });
    return z.NEVER;
  }
});
type ObsJson = z.infer<typeof jsonSchema>;

function decode(text: string | null): ObsMessage | null {
  const json = jsonSchema.safeParse(text);
  if (!json.success) return null;
  const message = messageSchema.safeParse(json.data);
  return message.success ? message.data : null;
}

const streamStatusSchema = z.object({
  outputActive: z.boolean(),
  outputReconnecting: z.boolean(),
  outputTimecode: z.string(),
  outputDuration: z.number(),
  outputCongestion: z.number(),
  outputBytes: z.number(),
  outputSkippedFrames: z.number(),
  outputTotalFrames: z.number(),
}) satisfies z.ZodType<ObsStreamStatus>;
const statsSchema = z.object({
  cpuUsage: z.number(),
  memoryUsage: z.number(),
  activeFps: z.number(),
  averageFrameRenderTime: z.number(),
  renderSkippedFrames: z.number(),
  renderTotalFrames: z.number(),
  outputSkippedFrames: z.number(),
  outputTotalFrames: z.number(),
}) satisfies z.ZodType<ObsStats>;
const sceneListSchema = z.object({
  currentProgramSceneName: z.string().nullable(),
  scenes: z.array(z.object({ sceneName: z.string(), sceneIndex: z.number() })),
});
const programSceneSchema = z.object({ sceneName: z.string() });

/** `base64(sha256(base64(sha256(password + salt)) + challenge))`, as the protocol defines it. */
export function obsAuthentication(password: string, salt: string, challenge: string): string {
  const secret = new Bun.CryptoHasher("sha256").update(password + salt).digest("base64");
  return new Bun.CryptoHasher("sha256").update(secret + challenge).digest("base64");
}

type ObsRequest = {
  readonly requestType: string;
  readonly requestData: Readonly<Record<string, string>> | null;
};
type RequestFrame = {
  requestType: string;
  requestId: string;
  requestData?: Record<string, string>;
};
type IdentifyFrame = { rpcVersion: number; eventSubscriptions: number; authentication?: string };

function requestFor(command: ObsCommand): ObsRequest {
  switch (command.kind) {
    case "start_stream":
      return { requestType: "StartStream", requestData: null };
    case "stop_stream":
      return { requestType: "StopStream", requestData: null };
    case "set_scene":
      return {
        requestType: "SetCurrentProgramScene",
        requestData: { sceneName: command.sceneName },
      };
  }
}

type ObsRawReply = ObsReply<ObsJson>;
type Pending = { readonly settle: (reply: ObsRawReply) => void; readonly cancel: () => void };
type Phase = "opening" | "hello" | "identifying" | "identified" | "closed";

/**
 * Connects to OBS's WebSocket server. The password only answers the challenge: it is never sent, logged or kept on
 * the session.
 */
export function createObsWebSocketConnector(dependencies: {
  readonly socket: ObsSocketFactory;
  /** Runs `run` after `ms`; returns a cancel function. */
  readonly schedule: (run: () => void, ms: number) => () => void;
  readonly connectTimeoutMs?: number;
  readonly requestTimeoutMs?: number;
  readonly requestId?: () => string;
}): ObsConnector {
  const connectTimeoutMs = dependencies.connectTimeoutMs ?? 5_000;
  const requestTimeoutMs = dependencies.requestTimeoutMs ?? 10_000;
  const requestId = dependencies.requestId ?? (() => crypto.randomUUID());

  return {
    connect(target: ObsTarget, handlers): Promise<ObsConnectResult> {
      const where = obsAddress(target.host, target.port);
      const unreachable = `Could not reach OBS at ${where}. Check that OBS is running and that Tools → WebSocket Server Settings → Enable WebSocket server is on with this port; retrying automatically.`;
      const notObs = `Something answered at ${where}, but it is not OBS's WebSocket server (OBS 28 or newer). Check the host and port.`;
      const wrongPassword = `OBS rejected the password for ${where}. Copy it from OBS (Tools → WebSocket Server Settings → Show Connect Info), then save again.`;
      const needsPassword = `OBS at ${where} asks for a password. Copy it from OBS (Tools → WebSocket Server Settings → Show Connect Info), then save again.`;

      return new Promise((resolve) => {
        let phase: Phase = "opening";
        let socket: ObsSocket | null = null;
        let finished = false;
        let obsVersion = "";
        const pending = new Map<string, Pending>();
        let cancelConnect: (() => void) | null = null;

        function finish(result: ObsConnectResult) {
          if (finished) return;
          finished = true;
          cancelConnect?.();
          resolve(result);
        }
        function fail(result: Exclude<ObsConnectResult, { kind: "connected" }>) {
          phase = "closed";
          socket?.close();
          finish(result);
        }
        function settleAll(message: string) {
          for (const waiting of pending.values()) {
            waiting.cancel();
            waiting.settle({ kind: "uncertain", message });
          }
          pending.clear();
        }

        function send(request: ObsRequest): Promise<ObsRawReply> {
          const open = socket;
          if (phase !== "identified" || !open)
            return Promise.resolve({ kind: "failed", message: "OBS is not connected." });
          const id = requestId();
          const frame: RequestFrame = { requestType: request.requestType, requestId: id };
          if (request.requestData) frame.requestData = { ...request.requestData };
          return new Promise((settle) => {
            const cancel = dependencies.schedule(() => {
              pending.delete(id);
              settle({
                kind: "uncertain",
                message: `OBS did not answer ${request.requestType} within ${requestTimeoutMs / 1000} seconds.`,
              });
            }, requestTimeoutMs);
            pending.set(id, { cancel, settle });
            try {
              open.send(JSON.stringify({ op: opcode.request, d: frame }));
            } catch {
              pending.delete(id);
              cancel();
              settle({
                kind: "uncertain",
                message: `The connection to OBS failed while sending ${request.requestType}.`,
              });
            }
          });
        }

        async function read<T>(requestType: string, schema: z.ZodType<T>): Promise<ObsReply<T>> {
          const reply = await send({ requestType, requestData: null });
          if (reply.kind !== "ok") return reply;
          const parsed = schema.safeParse(reply.value);
          return parsed.success
            ? { kind: "ok", value: parsed.data }
            : { kind: "failed", message: `OBS sent an unexpected ${requestType} answer.` };
        }

        const session = (version: string): ObsSession => ({
          obsVersion: version,
          streamStatus: () => read("GetStreamStatus", streamStatusSchema),
          stats: () => read("GetStats", statsSchema),
          programScene: async () => {
            const reply = await read("GetCurrentProgramScene", programSceneSchema);
            return reply.kind === "ok" ? { kind: "ok", value: reply.value.sceneName } : reply;
          },
          scenes: async (): Promise<ObsReply<ObsScenes>> => {
            const reply = await read("GetSceneList", sceneListSchema);
            if (reply.kind !== "ok") return reply;
            // OBS lists scenes bottom-up (index 0 is the last row of its Scenes dock).
            const names = reply.value.scenes
              .toSorted((a, b) => b.sceneIndex - a.sceneIndex)
              .map((scene) => scene.sceneName);
            return { kind: "ok", value: { current: reply.value.currentProgramSceneName, names } };
          },
          command: async (command) => {
            const reply = await send(requestFor(command));
            return reply.kind === "ok" ? { kind: "ok", value: undefined } : reply;
          },
          close: () => {
            phase = "closed";
            settleAll("The OBS connection was closed before OBS answered.");
            socket?.close();
          },
        });

        function closedReason(code: number): ObsClosed {
          if (code === closeCode.authenticationFailed)
            return { kind: "auth_failed", message: wrongPassword };
          if (code === closeCode.unsupportedRpcVersion)
            return {
              kind: "rejected",
              message: `OBS at ${where} speaks an obs-websocket version this app does not support. Update OBS to version 28 or newer, then save again.`,
            };
          if (code === closeCode.sessionInvalidated)
            return {
              kind: "rejected",
              message:
                "OBS ended this connection (kicked from its WebSocket session list). Save the OBS connection again to reconnect.",
            };
          return { kind: "lost", message: `Lost the connection to OBS at ${where}; reconnecting.` };
        }

        function identify(message: Extract<ObsMessage, { op: 0 }>) {
          if (message.d.rpcVersion < rpcVersion)
            return fail({
              kind: "rejected",
              message: `OBS at ${where} is too old for this app. Update OBS to version 28 or newer.`,
            });
          const challenge = message.d.authentication;
          const frame: IdentifyFrame = { rpcVersion, eventSubscriptions };
          if (challenge) {
            if (target.password === null)
              return fail({ kind: "auth_failed", message: needsPassword });
            frame.authentication = obsAuthentication(
              target.password,
              challenge.salt,
              challenge.challenge,
            );
          }
          obsVersion = message.d.obsStudioVersion;
          phase = "identifying";
          socket?.send(JSON.stringify({ op: opcode.identify, d: frame }));
        }

        function onMessage(text: string | null) {
          const message = decode(text);
          if (phase === "opening" || phase === "hello") {
            if (message?.op !== opcode.hello) return fail({ kind: "unreachable", message: notObs });
            return identify(message);
          }
          if (phase === "identifying") {
            if (message?.op !== opcode.identified)
              return fail({ kind: "unreachable", message: notObs });
            phase = "identified";
            return finish({ kind: "connected", session: session(obsVersion) });
          }
          if (phase !== "identified" || !message) return;
          if (message.op === opcode.event) return handlers.onEvent(message.d);
          if (message.op !== opcode.response) return;
          const waiting = pending.get(message.d.requestId);
          if (!waiting) return;
          pending.delete(message.d.requestId);
          waiting.cancel();
          const status = message.d.requestStatus;
          waiting.settle(
            status.result
              ? { kind: "ok", value: message.d.responseData ?? {} }
              : {
                  kind: "failed",
                  message: `${status.comment ?? `request failed with code ${status.code}`}.`,
                },
          );
        }

        function onClose(code: number) {
          const was = phase;
          phase = "closed";
          socket = null;
          settleAll("The connection to OBS dropped before OBS answered.");
          if (was === "closed") return;
          const reason = closedReason(code);
          if (was === "identified") return handlers.onClosed(reason);
          if (reason.kind === "auth_failed" || reason.kind === "rejected")
            return finish({ kind: reason.kind, message: reason.message });
          finish({ kind: "unreachable", message: was === "opening" ? unreachable : notObs });
        }

        cancelConnect = dependencies.schedule(
          () => fail({ kind: "unreachable", message: phase === "opening" ? unreachable : notObs }),
          connectTimeoutMs,
        );
        try {
          socket = dependencies.socket(`ws://${where}`, {
            open: () => {
              if (phase === "opening") phase = "hello";
            },
            message: onMessage,
            close: onClose,
          });
        } catch {
          fail({ kind: "unreachable", message: unreachable });
        }
      });
    },
  };
}
