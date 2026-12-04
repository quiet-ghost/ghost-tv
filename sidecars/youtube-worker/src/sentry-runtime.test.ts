import { describe, expect, it } from "@effect/vitest";
import type { Event, StackFrame } from "@sentry/node";
import { SentryRuntime } from "./sentry-runtime.js";

function event(frames: StackFrame[]): Event {
  return { exception: { values: [{ type: "TypeError", stacktrace: { frames } }] } };
}

function inApp(marked: Event): Array<boolean | undefined> {
  return (marked.exception?.values?.[0]?.stacktrace?.frames ?? []).map((frame) => frame.in_app);
}

describe("Sentry under the compiled worker's runtime", () => {
  it("marks the compiled worker's frames ours and its packages' not, with either slash", () => {
    const marked = SentryRuntime.markInApp(event([
      { filename: "src/youtube-fetch.ts", in_app: false },
      { filename: "src\\youtube-catalog.ts", in_app: false },
      { filename: "../../node_modules/youtubei.js/dist/src/utils/HTTPClient.js", in_app: true },
      { filename: "..\\..\\node_modules\\tough-cookie\\dist\\index.js", in_app: true },
    ]));
    expect(inApp(marked)).toEqual([true, true, false, false]);
  });

  it("leaves Node's frames as Sentry set them", () => {
    const frames: StackFrame[] = [
      { filename: "/opt/ghost-tv/usr/lib/ghost-tv/youtube-worker/dist/main.js", in_app: true },
      { filename: "C:\\ghost-tv\\youtube-worker\\dist\\main.js", in_app: true },
      { filename: "node:internal/process/task_queues", in_app: false },
      { filename: "/opt/ghost-tv/usr/lib/ghost-tv/youtube-worker/node_modules/@sentry/core/build/esm/index.js", in_app: false },
      { filename: "/opt/x/src/elsewhere.js" },
    ];
    expect(inApp(SentryRuntime.markInApp(event(frames)))).toEqual([true, true, false, false, undefined]);
  });

  it("leaves an event without a stack trace alone", () => {
    expect(SentryRuntime.markInApp({ message: "x" })).toEqual({ message: "x" });
  });

  it("tags reports from Bun's runtime, and only those", () => {
    expect(SentryRuntime.tags({ node: "24.3.0", bun: "1.4.5" })).toEqual({ runtime: "bun" });
    expect(SentryRuntime.tags({ node: "24.3.0" })).toEqual({});
  });
});
