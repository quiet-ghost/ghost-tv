import { createInterface } from "node:readline";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as References from "effect/References";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { Log } from "youtubei.js";
import { BrowserSessions } from "./browser-session.js";
import { Keyring } from "./chromium-keyring.js";
import { WorkerRequests } from "./worker-dispatch.js";
import { WorkerLoop } from "./worker-loop.js";
import { WorkerTracing } from "./worker-tracing.js";
import { YouTubeCatalog } from "./youtube-catalog.js";
import { NetworkFetch } from "./youtube-fetch.js";

/** stdin failed while the worker read its requests. */
class StdinUnreadable extends Schema.TaggedError<StdinUnreadable>()("StdinUnreadable", { cause: Schema.Defect() }) {}

// stdout is exclusively the JSON-lines protocol. SDK diagnostics may contain sensitive URLs.
Log.setLevel(Log.Level.NONE);

const WorkerLive = WorkerRequests.layer.pipe(
  Layer.provide(Layer.mergeAll(YouTubeCatalog.layerFromNetwork, BrowserSessions.layer)),
  Layer.provide(Layer.mergeAll(NetworkFetch.layer, Keyring.layer)),
  Layer.provideMerge(WorkerTracing.layer),
  // Effect's own logs (none are written on purpose) keep off the protocol.
  Layer.provideMerge(Layer.succeed(References.LogToStderr, true)),
);

const lines = Stream.fromAsyncIterable(
  createInterface({ input: process.stdin, crlfDelay: Infinity }),
  (cause) => new StdinUnreadable({ cause }),
);
const write = (line: string) => Effect.sync(() => { process.stdout.write(line); });

// Ends when stdin closes, after the request in progress has its reply.
await Effect.runPromise(WorkerLoop.run(lines, write).pipe(Effect.provide(WorkerLive)));
