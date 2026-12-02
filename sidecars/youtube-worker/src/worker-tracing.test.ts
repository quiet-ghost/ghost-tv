import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import { BrowserSessions } from "./browser-session.js";
import { Keyring } from "./chromium-keyring.js";
import { Telemetry, type SentryApi, type SentrySpan } from "./telemetry.js";
import { WorkerRequests } from "./worker-dispatch.js";
import { WorkerLoop } from "./worker-loop.js";
import { WorkerTracing } from "./worker-tracing.js";
import { YouTubeCatalog } from "./youtube-catalog.js";
import { NetworkFetch } from "./youtube-fetch.js";

/** A span the fake Sentry started. */
class FakeSpan implements SentrySpan {
  ended = false;
  status: number | undefined;
  constructor(readonly name: string, readonly op: string) {}
  end(): void { this.ended = true; }
  setStatus(status: { code: 0 | 1 | 2 }): void { this.status = status.code; }
}

const spans: FakeSpan[] = [];
/** The spans started as a trace of their own. */
const traces: string[] = [];
let inNewTrace = false;
const warnings: { message: string; attributes: { method: string; code: string } }[] = [];
let active: FakeSpan | null = null;

/** Sentry, as instrument.ts attaches it, recording instead of sending. */
const sentry: SentryApi<FakeSpan> = {
  startInactiveSpan: ({ name, op }) => {
    const span = new FakeSpan(name, op);
    if (inNewTrace) traces.push(name);
    spans.push(span);
    return span;
  },
  withActiveSpan: (span, callback) => {
    const previous = active;
    active = span;
    try {
      return callback();
    } finally {
      active = previous;
    }
  },
  startNewTrace: (callback) => {
    inNewTrace = true;
    try {
      return callback();
    } finally {
      inNewTrace = false;
    }
  },
  logger: { warn: (message, attributes) => { warnings.push({ message, attributes }); } },
};
Telemetry.attach(sentry);

/** Which span was Sentry's active one when the provider's request went out. */
const activeAtRequest: (string | undefined)[] = [];
const network: typeof fetch = async () => {
  activeAtRequest.push(active?.name);
  return new Response("synthetic-provider-detail", { status: 503 });
};
const keyring = Layer.succeed(Keyring, Keyring.of({ lookup: () => Effect.succeed({ kind: "absent" }) }));
const worker = Layer.mergeAll(
  WorkerTracing.layer,
  WorkerRequests.layer.pipe(
    Layer.provide(Layer.mergeAll(YouTubeCatalog.layerFromNetwork, BrowserSessions.layer.pipe(Layer.provide(keyring)))),
    Layer.provide(NetworkFetch.layerWith(network)),
  ),
);

/** What the loop writes for one request line. */
function replyTo(line: string) {
  return Effect.gen(function* () {
    const written: string[] = [];
    yield* WorkerLoop.run(Stream.make(line), (reply) => Effect.sync(() => { written.push(reply); }));
    return written.join("");
  });
}

describe("crash reports for requests (Sentry mocked)", () => {
  it.effect("traces a request as one span (not the spans inside it), with the provider's HTTP call inside it, and logs its failure by code", () =>
    Effect.gen(function* () {
      spans.length = 0;
      traces.length = 0;
      warnings.length = 0;
      const line = yield* replyTo('{"id":"1","method":"search_suggestions","query":"lofi"}');
      expect(line).toContain('"code":"provider_unavailable"');

      // YouTubeCatalog.execute and YouTubeSuggestions.suggest run inside it, as Effect spans only.
      expect(spans.map((span) => [span.name, span.op, span.ended, span.status])).toEqual([["search_suggestions", "worker.request", true, undefined]]);
      // In a trace of its own, so each request is sampled on its own.
      expect(traces).toEqual(["search_suggestions"]);
      expect(activeAtRequest).toEqual(["search_suggestions"]);
      expect(active).toBeNull();
      // The failure reaches Sentry as its code only: never the provider's reply or the message.
      expect(warnings).toEqual([{ message: "search_suggestions failed: provider_unavailable",
        attributes: { method: "search_suggestions", code: "provider_unavailable" } }]);
      expect(JSON.stringify(warnings)).not.toContain("synthetic-provider-detail");
    }).pipe(Effect.provide(worker)));

  it.effect("logs a refused line without a span", () => Effect.gen(function* () {
    spans.length = 0;
    warnings.length = 0;
    yield* replyTo('{"id":"2","method":"status","cookie":"SAPISID=synthetic-secret"}');
    expect(spans).toEqual([]);
    expect(warnings).toEqual([{ message: "invalid_request failed: invalid_request",
      attributes: { method: "invalid_request", code: "invalid_request" } }]);
    expect(JSON.stringify(warnings)).not.toContain("synthetic-secret");
  }).pipe(Effect.provide(worker)));

  it("keeps the signed-in account's names for scrubbing reports", () => {
    Telemetry.observe("status", { id: "3", ok: true, result: { kind: "status", account: "connected",
      account_name: "Fixture Person", account_handle: "@fixturehandle", account_avatar: null, history_sync: false } });
    expect(Telemetry.accounts()).toEqual(expect.arrayContaining(["Fixture Person", "@fixturehandle", "fixturehandle"]));
  });
});
