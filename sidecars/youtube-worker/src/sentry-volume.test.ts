import { describe, expect, it } from "@effect/vitest";
import type { ErrorEvent } from "@sentry/node";
import { REPEAT_WINDOW_MS, Repeats, SentryVolume } from "./sentry-volume.js";

const MINUTE = 60_000;
const failure = (value: string): ErrorEvent => ({ type: undefined, exception: { values: [{ type: "TypeError", value }] } });

describe("crash report volume", () => {
  it("sends a repeated error once per window and counts its repeats", () => {
    const repeats = new Repeats();
    expect(repeats.check("TypeError: x", 0)).toEqual({ kind: "report", suppressed: 0 });
    expect(repeats.check("TypeError: x", MINUTE)).toEqual({ kind: "suppress", count: 1 });
    expect(repeats.check("TypeError: x", 9 * MINUTE)).toEqual({ kind: "suppress", count: 2 });
    // Another error isn't held back by the first.
    expect(repeats.check("Error: y", 9 * MINUTE)).toEqual({ kind: "report", suppressed: 0 });
    expect(repeats.check("TypeError: x", REPEAT_WINDOW_MS)).toEqual({ kind: "report", suppressed: 2 });
    expect(repeats.check("TypeError: x", REPEAT_WINDOW_MS + MINUTE)).toEqual({ kind: "suppress", count: 1 });
  });

  it("forgets errors not seen for a window", () => {
    const repeats = new Repeats();
    repeats.check("a", 0);
    repeats.check("b", 5 * MINUTE);
    repeats.check("c", 12 * MINUTE);
    expect(repeats.keys()).toEqual(["b", "c"]);
  });

  it("turns a repeat into a breadcrumb with its count, and says how many on the next event", () => {
    const repeats = new Repeats();
    expect(repeats.admit(failure("player failed"), 0)).toEqual({ kind: "send", event: failure("player failed") });
    expect(repeats.admit(failure("player failed"), MINUTE)).toEqual({ kind: "breadcrumb", breadcrumb: {
      category: "repeat", level: "error", message: "TypeError: player failed (again, 1× since it was reported)", data: { repeats: 1 } } });
    expect(repeats.admit(failure("another failure"), MINUTE)).toMatchObject({ kind: "send" });
    expect(repeats.admit(failure("player failed"), 11 * MINUTE)).toEqual({ kind: "send", event: { ...failure("player failed"), extra: { repeats: 1 } } });
  });

  it("tells errors apart by their exceptions, or their message", () => {
    expect(SentryVolume.key({ type: undefined, message: "worker stopped" })).toBe("worker stopped");
    expect(SentryVolume.key({ type: undefined, exception: { values: [{ type: "Error", value: "outer" }, { type: "TypeError", value: "inner" }] } }))
      .toBe("Error: outer\nTypeError: inner");
    expect(SentryVolume.key({ type: undefined })).toBeNull();
    const event: ErrorEvent = { type: undefined };
    expect(new Repeats().admit(event, 0)).toEqual({ kind: "send", event });
  });

  it("keeps only the OS's name and version, the runtime and the trace", () => {
    const event: ErrorEvent = {
      type: undefined,
      release: "ghost-tv@0.0.1",
      environment: "release",
      modules: { "youtubei.js": "18.3.0" },
      contexts: {
        os: { name: "Arch Linux", version: "rolling", kernel_version: "7.2.15-1-fixture", build: "x" },
        runtime: { name: "node", version: "v26.13.1" },
        trace: { trace_id: "a".repeat(32), span_id: "b".repeat(16) },
        app: { app_start_time: "2026-01-01T00:00:00Z", app_memory: 123 },
        device: { cpu_description: "Fixture CPU", memory_size: 1, processor_count: 16, boot_time: "x" },
        culture: { locale: "en-US", timezone: "Europe/Fixture" },
        cloud_resource: {},
      },
    };
    expect(SentryVolume.trim(event)).toEqual({
      type: undefined,
      release: "ghost-tv@0.0.1",
      environment: "release",
      contexts: {
        os: { name: "Arch Linux", version: "rolling" },
        runtime: { name: "node", version: "v26.13.1" },
        trace: { trace_id: "a".repeat(32), span_id: "b".repeat(16) },
      },
    });
  });

  it("keeps the OS's name and version on spans, not the device's or the kernel's", () => {
    const span = { trace_id: "a".repeat(32), span_id: "b".repeat(16), name: "status", start_timestamp: 1, status: "ok" as const, is_segment: true,
      attributes: { "os.name": "Linux", "os.version": "rolling", "os.kernel_version": "7.2.15", "os.build": "x", "device.cpu.description": "Fixture CPU",
        "app.memory": 1, "culture.timezone": "Europe/Fixture", "cloud.provider": "x", "sentry.op": "worker.request" } };
    expect(SentryVolume.span(span).attributes).toEqual({ "os.name": "Linux", "os.version": "rolling", "sentry.op": "worker.request" });
  });
});
