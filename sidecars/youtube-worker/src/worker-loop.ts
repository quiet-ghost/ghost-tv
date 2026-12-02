import * as Effect from "effect/Effect";
import * as FiberMap from "effect/FiberMap";
import * as Result from "effect/Result";
import * as Stream from "effect/Stream";
import { Telemetry } from "./telemetry.js";
import { type DispatchedRequest, WorkerRequests } from "./worker-dispatch.js";
import { RequestCancelled, WorkerFailure } from "./worker-errors.js";
import { parseWorkerRequest, type WorkerRequest, type WorkerResponse } from "./worker-protocol.js";

/** Imports that wait on the person (the keyring's unlock prompt) and are answered off the serial path. */
type BackgroundRequests = FiberMap.FiberMap<string, void, never>;

/**
 * The JSON-lines protocol: request lines in, one reply line each, matched by `id`. Requests are
 * answered one at a time, in order (no unbounded provider concurrency or out-of-order feed
 * pages), except a browser import: it can wait up to a minute on the keyring's unlock prompt, so
 * it runs beside the others and replies when done, and a `cancel` line stops it.
 */
export const WorkerLoop = {
  /** Answers `lines` until they end, then waits for the imports still running to reply. */
  run<E>(lines: Stream.Stream<string, E>, write: (line: string) => Effect.Effect<void>): Effect.Effect<void, E, WorkerRequests> {
    return Effect.scoped(Effect.gen(function* () {
      const requests = yield* WorkerRequests;
      const background: BackgroundRequests = yield* FiberMap.make<string, void, never>();

      /** `request`'s reply (and what it says before), in its own span named by its method. */
      const answer = (request: DispatchedRequest) => requests.handle(
        request, (result) => write(line({ id: request.id, ok: true, result })),
      ).pipe(Effect.withSpan(request.method), Effect.flatMap((response) => write(observed(request.method, response))));

      yield* Stream.runForEach(lines, (text) => {
        const parsed = parseWorkerRequest(text);
        if (Result.isFailure(parsed)) return write(observed("invalid_request", parsed.failure.response));
        const request = parsed.success;
        if (request.method === "cancel") return cancel(background, request, write);
        if (request.method !== "browser_import") return answer(request);
        // Interrupted before its reply was written: the reply says so instead.
        const replied = answer(request).pipe(Effect.onInterrupt(() =>
          write(observed(request.method, { id: request.id, ok: false, error: WorkerFailure.toWire(new RequestCancelled()) }))));
        return Effect.asVoid(FiberMap.run(background, request.id, replied));
      });
      yield* FiberMap.awaitEmpty(background);
    }));
  },
} as const;

/** Stops the import `request.request` if it's running (it replies cancelled first), then answers. */
function cancel(
  background: BackgroundRequests, request: Extract<WorkerRequest, { method: "cancel" }>, write: (line: string) => Effect.Effect<void>,
): Effect.Effect<void> {
  return Effect.gen(function* () {
    const running = yield* FiberMap.has(background, request.request);
    // Waits for the import to stop: its secret-tool process is gone and its reply written.
    yield* FiberMap.remove(background, request.request);
    yield* write(observed("cancel", { id: request.id, ok: true, result: { kind: "cancelled", request: request.request, running } }));
  });
}

function observed(method: string, response: WorkerResponse): string {
  Telemetry.observe(method, response);
  return line(response);
}

function line(response: WorkerResponse): string {
  return `${JSON.stringify(response)}\n`;
}
