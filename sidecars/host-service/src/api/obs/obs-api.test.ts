import { expect, it } from "bun:test";
import { createHash } from "node:crypto";
import { Hono } from "hono";
import { z } from "zod";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { obsConnectionSettingsSchema } from "@ghost-stream/domain/obs/obs-connection.ts";
import type { ObsPasswordInput } from "@ghost-stream/domain/obs/obs-connection.ts";
import {
  createObsMonitor,
  obsStatusViewSchema,
  obsTestResultSchema,
} from "@ghost-stream/domain/obs/obs-monitor.ts";
import { createSecretBox } from "../../adapters/host/secret-box";
import { createObsWebSocketConnector } from "../../adapters/obs/obs-websocket";
import type { ObsSocketFactory } from "../../adapters/obs/obs-websocket";
import { createLocalLedger } from "../../storage/local-ledger";
import { createObsApi } from "./obs-api";

type Json = string | number | boolean | null | readonly Json[] | { readonly [key: string]: Json };
const schedule = () => () => {};

const sha = (text: string) => createHash("sha256").update(text).digest("base64");
const requestSchema = z.object({
  op: z.number(),
  d: z.object({
    requestType: z.string().optional(),
    requestId: z.string().optional(),
    authentication: z.string().optional(),
  }),
});

/**
 * OBS with a password, streaming 6,000 kbps: each GetStreamStatus adds 1.5 MB, and polls are 2 s apart. `identified`
 * resolves once it accepts a client's Identify (the handshake's end).
 */
function fakeObs(password: string) {
  const requests: string[] = [];
  const identified = Promise.withResolvers<void>();
  let bytes = 0;
  const respond = (type: string): Json => {
    switch (type) {
      case "GetStreamStatus":
        return {
          outputActive: true,
          outputReconnecting: false,
          outputTimecode: "00:30:00.000",
          outputDuration: 1_800_000,
          outputCongestion: 0,
          outputBytes: (bytes += 1_500_000),
          outputSkippedFrames: 5,
          outputTotalFrames: 108_000,
        };
      case "GetStats":
        return {
          cpuUsage: 8.25,
          memoryUsage: 640,
          activeFps: 60,
          averageFrameRenderTime: 2.04,
          renderSkippedFrames: 0,
          renderTotalFrames: 108_000,
          outputSkippedFrames: 0,
          outputTotalFrames: 108_000,
        };
      case "GetCurrentProgramScene":
        return { sceneName: "Gameplay", sceneUuid: "b" };
      case "GetSceneList":
        return {
          currentProgramSceneName: "Gameplay",
          scenes: [
            { sceneIndex: 0, sceneName: "BRB" },
            { sceneIndex: 1, sceneName: "Gameplay" },
          ],
        };
      default:
        return {};
    }
  };
  const factory: ObsSocketFactory = (_url, handlers) => {
    const reply = (message: Json) => handlers.message(JSON.stringify(message));
    queueMicrotask(() => {
      handlers.open();
      reply({
        op: 0,
        d: {
          obsStudioVersion: "31.0.2",
          rpcVersion: 1,
          authentication: { salt: "s", challenge: "c" },
        },
      });
    });
    return {
      send(text) {
        const frame = requestSchema.parse(JSON.parse(text));
        if (frame.op === 1) {
          if (frame.d.authentication !== sha(sha(`${password}s`) + "c"))
            return handlers.close(4009);
          reply({ op: 2, d: { negotiatedRpcVersion: 1 } });
          return identified.resolve();
        }
        const type = frame.d.requestType ?? "";
        requests.push(type);
        reply({
          op: 7,
          d: {
            requestType: type,
            requestId: frame.d.requestId ?? "",
            requestStatus: { result: true, code: 100 },
            responseData: respond(type),
          },
        });
      },
      close: () => queueMicrotask(() => handlers.close(1000)),
    };
  };
  return { factory, requests, identified: identified.promise };
}

async function fixture(actor: LedgerActor = LedgerActor.owner) {
  let now = 5_000_000;
  const database = createLocalLedger(":memory:");
  const key = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("hex");
  const box = await createSecretBox(key);
  if (!box.ok) throw new Error(box.error.message);
  const obs = fakeObs("letmein");
  const monitor = createObsMonitor({
    store: database.obsConnection,
    box: box.value,
    connector: createObsWebSocketConnector({ socket: obs.factory, schedule }),
    now: () => now,
    schedule,
  });
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route("/api/obs", createObsApi(monitor));
  const send = (method: string, path: string, body?: Json) =>
    app.request(`/api/obs${path}`, {
      method,
      headers: { "Content-Type": "application/json" },
      body: body === undefined ? null : JSON.stringify(body),
    });
  return {
    send,
    database,
    obs,
    advance: (ms: number) => {
      now += ms;
    },
    settle: () => new Promise((resolve) => setImmediate(resolve)),
  };
}

const settings = (password: ObsPasswordInput) => ({
  enabled: true,
  host: "127.0.0.1",
  port: 4455,
  password,
});

it("is owner-only", async () => {
  const f = await fixture(
    LedgerActor.member(twitchUserIdSchema.parse("2002"), ["calls", "widgets"]),
  );
  for (const [method, path] of [
    ["GET", "/connection"],
    ["GET", "/status"],
    ["POST", "/commands"],
  ] as const) {
    const response = await f.send(method, path);
    expect(response.status).toBe(403);
  }
});

it("says why OBS is off where the service has no monitor", async () => {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", LedgerActor.owner);
    await next();
  });
  app.route("/api/obs", createObsApi(null));
  const response = await app.request("/api/obs/status");
  expect(await response.json()).toMatchObject({ error: { code: "storage_unavailable" } });
});

it("saves the password sealed and never returns it", async () => {
  const f = await fixture();
  expect(
    obsConnectionSettingsSchema.parse(await (await f.send("GET", "/connection")).json()),
  ).toEqual({ enabled: false, host: "127.0.0.1", port: 4455, hasPassword: false });
  const saved = await f.send("PUT", "/connection", settings({ kind: "set", value: "letmein" }));
  const body = await saved.text();
  expect(body).not.toContain("letmein");
  expect(obsConnectionSettingsSchema.parse(JSON.parse(body))).toMatchObject({ hasPassword: true });
  const stored = f.database.obsConnection.read();
  expect(JSON.stringify(stored)).not.toContain("letmein");
  expect(stored).toMatchObject({ ok: true, value: { password: { nonce: expect.any(String) } } });
  expect(await (await f.send("PUT", "/connection", { enabled: true })).json()).toMatchObject({
    error: { code: "invalid_input" },
  });
});

it("tests a connection, telling a wrong password from a right one", async () => {
  const f = await fixture();
  const wrong = await f.send("POST", "/connection/test", settings({ kind: "set", value: "nope" }));
  expect(obsTestResultSchema.parse(await wrong.json())).toMatchObject({ kind: "auth_failed" });
  const right = await f.send(
    "POST",
    "/connection/test",
    settings({ kind: "set", value: "letmein" }),
  );
  expect(obsTestResultSchema.parse(await right.json())).toEqual({
    kind: "connected",
    message: "Connected to OBS 31.0.2 at 127.0.0.1:4455.",
  });
  // Testing saves nothing.
  expect(await (await f.send("GET", "/connection")).json()).toMatchObject({ enabled: false });
});

it("reports stream health with bitrate from byte deltas, and runs commands", async () => {
  const f = await fixture();
  await f.send("PUT", "/connection", settings({ kind: "set", value: "letmein" }));
  // The monitor opens the sealed password (WebCrypto, which resolves off the event loop) before it connects, so a
  // single turn isn't enough: wait for the handshake, then let the rest (connected state, scene list) run. Past
  // the handshake the fake answers synchronously, so one turn settles it.
  await f.obs.identified;
  await f.settle();
  const first = obsStatusViewSchema.parse(await (await f.send("GET", "/status")).json());
  expect(first.connection).toEqual({
    kind: "connected",
    address: "127.0.0.1:4455",
    obsVersion: "31.0.2",
  });
  expect(first.scenes).toEqual(["Gameplay", "BRB"]);
  expect(first.stream).toMatchObject({ live: true, uptime: "0:30:00", bitrate: "—" });
  f.advance(2_000);
  const confirmMissing = await f.send("POST", "/commands", { kind: "stop_stream" });
  expect(await confirmMissing.json()).toMatchObject({ error: { code: "invalid_input" } });
  expect(f.obs.requests).not.toContain("StopStream");
  const switched = obsStatusViewSchema.parse(
    await (await f.send("POST", "/commands", { kind: "set_scene", sceneName: "BRB" })).json(),
  );
  expect(f.obs.requests).toContain("SetCurrentProgramScene");
  expect(switched.stream).toMatchObject({
    bitrateKbps: 6_000,
    bitrate: "6,000 kbps",
    dropped: { label: "5 (0.00%)" },
    cpu: "8.3%",
    fps: "60.00",
    renderTime: "2.0 ms",
  });
  expect(switched.bitrateHistory).toEqual([6_000]);
});
