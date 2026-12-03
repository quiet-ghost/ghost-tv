import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "@effect/vitest";
import type * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { WorkerRequests } from "./worker-dispatch.js";
import { WorkerLoop } from "./worker-loop.js";

/** Requests answered with their own method after yielding, counting how many run at once. */
function countingRequests(running: { now: number; most: number }) {
  return Layer.succeed(WorkerRequests, WorkerRequests.of({ handle: (request) => Effect.gen(function* () {
    running.now += 1;
    running.most = Math.max(running.most, running.now);
    yield* Effect.yieldNow;
    running.now -= 1;
    return { id: request.id, ok: true, result: { kind: "history_preference", enabled: request.method === "status" } };
  }) }));
}

describe("the JSON-lines loop", () => {
  it.effect("answers every line in order, one request at a time, and ends when its input does", () => Effect.gen(function* () {
    const running = { now: 0, most: 0 };
    const written: string[] = [];
    yield* WorkerLoop.run(
      Stream.make('{"id":"1","method":"status"}', "not JSON", '{"id":"2","method":"disconnect"}', '{"id":"3","method":"status"}'),
      (line) => Effect.sync(() => { written.push(line); }),
    ).pipe(Effect.provide(countingRequests(running)));
    expect(written).toEqual([
      '{"id":"1","ok":true,"result":{"kind":"history_preference","enabled":true}}\n',
      '{"id":null,"ok":false,"error":{"code":"invalid_request","message":"The worker request is invalid. Rebuild the worker and restart the app."}}\n',
      '{"id":"2","ok":true,"result":{"kind":"history_preference","enabled":false}}\n',
      '{"id":"3","ok":true,"result":{"kind":"history_preference","enabled":true}}\n',
    ]);
    expect(running.most).toBe(1);
  }));

  it.effect("stops reading when its input fails, after the replies already written", () => Effect.gen(function* () {
    const written: string[] = [];
    const failure = yield* Effect.flip(WorkerLoop.run(
      Stream.concat(Stream.make('{"id":"1","method":"status"}'), Stream.fail("stdin closed with an error")),
      (line) => Effect.sync(() => { written.push(line); }),
    ).pipe(Effect.provide(countingRequests({ now: 0, most: 0 }))));
    expect(failure).toBe("stdin closed with an error");
    expect(written).toHaveLength(1);
  }));

  it.effect("answers other requests while a browser import waits on the keyring, and a cancel stops the import", () => Effect.gen(function* () {
    const stopped: string[] = [];
    // An import that says it's waiting on the keyring's prompt, then waits for good.
    const requests = Layer.succeed(WorkerRequests, WorkerRequests.of({ handle: (request, interim) => request.method === "browser_import"
      ? interim({ kind: "keyring_prompt" }).pipe(Effect.andThen(Effect.never), Effect.onInterrupt(() => Effect.sync(() => { stopped.push(request.id); })))
      : Effect.succeed({ id: request.id, ok: true, result: { kind: "video_page", videos: [], feed_id: "1", page: 0, continuation: null } }) }));
    const input = yield* Queue.unbounded<string, Cause.Done>();
    const output = yield* Queue.unbounded<string>();
    const loop = yield* Effect.forkChild(WorkerLoop.run(Stream.fromQueue(input), (line) => Queue.offer(output, line).pipe(Effect.asVoid))
      .pipe(Effect.provide(requests)));
    const next = Effect.map(Queue.take(output), (line) => JSON.parse(line));

    yield* Queue.offer(input, JSON.stringify({ id: "1", method: "browser_import", engine: "chromium", profile_dir: join(tmpdir(), "u", "chromium", "Default"), keyring: ["chromium"], site: "youtube" }));
    expect(yield* next).toEqual({ id: "1", ok: true, result: { kind: "keyring_prompt" } });
    yield* Queue.offer(input, JSON.stringify({ id: "2", method: "section", section: "home" }));
    expect(yield* next).toMatchObject({ id: "2", ok: true, result: { kind: "video_page" } });

    yield* Queue.offer(input, JSON.stringify({ id: "3", method: "cancel", request: "1" }));
    expect(yield* next).toEqual({ id: "1", ok: false, error: { code: "cancelled", message: "The browser import was cancelled. Nothing was imported." } });
    expect(yield* next).toEqual({ id: "3", ok: true, result: { kind: "cancelled", request: "1", running: true } });
    expect(stopped).toEqual(["1"]);
    // A cancel for what already finished only says so.
    yield* Queue.offer(input, JSON.stringify({ id: "4", method: "cancel", request: "2" }));
    expect(yield* next).toEqual({ id: "4", ok: true, result: { kind: "cancelled", request: "2", running: false } });

    yield* Queue.end(input);
    yield* Fiber.join(loop);
    expect(yield* Queue.size(output)).toBe(0);
  }));

  it.effect("waits for an import still running when its input ends, so it still gets its reply", () => Effect.gen(function* () {
    const requests = Layer.succeed(WorkerRequests, WorkerRequests.of({ handle: (request) =>
      Effect.as(Effect.sleep("5 seconds"), { id: request.id, ok: true, result: { kind: "browser_session", cookie: null } }) }));
    const written: string[] = [];
    const loop = yield* Effect.forkChild(WorkerLoop.run(
      Stream.make(JSON.stringify({ id: "1", method: "browser_import", engine: "firefox", profile_dir: join(tmpdir(), "u", "firefox", "x"), keyring: [], site: "twitch" })),
      (line) => Effect.sync(() => { written.push(line); }),
    ).pipe(Effect.provide(requests)));
    yield* TestClock.adjust("5 seconds");
    yield* Fiber.join(loop);
    expect(written).toEqual(['{"id":"1","ok":true,"result":{"kind":"browser_session","cookie":null}}\n']);
  }));
});
