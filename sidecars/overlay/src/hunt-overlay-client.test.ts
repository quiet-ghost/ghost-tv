import { expect, it } from "bun:test";
import { createHuntOverlayPoller } from "./hunt-overlay-client";
import type { HuntOverlayConnection, HuntOverlayRead } from "./hunt-overlay-client";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";

function pollingClock() {
  const tasks = new Set<{ callback: () => void; delay: number }>();
  return {
    tasks,
    schedule(callback: () => void, delay: number) {
      const task = { callback, delay };
      tasks.add(task);
      return () => {
        tasks.delete(task);
      };
    },
    async fire(delay: number) {
      const task = [...tasks].find((item) => item.delay === delay);
      if (!task) throw new Error(`Missing ${delay}ms timer`);
      tasks.delete(task);
      task.callback();
      await Promise.resolve();
    },
  };
}

it("retains a marked stale frame on failure and clears it permanently on revocation", async () => {
  const clock = pollingClock();
  const published: HuntOverlayConnection[] = [];
  const outcomes: HuntOverlayRead[] = [
    {
      kind: "ready",
      state: { revision: 0, settings: HuntOverlaySettings.defaults(), display: { kind: "empty" } },
    },
    { kind: "failed" },
    { kind: "invalid" },
  ];
  const poller = createHuntOverlayPoller(
    "fixture",
    {
      read: async () => {
        const result = outcomes.shift();
        if (!result) throw new Error("Unexpected extra poll");
        return result;
      },
      schedule: clock.schedule,
      now: () => 1234,
    },
    (connection) => published.push(connection),
  );
  await Promise.resolve();
  expect(published.at(-1)).toMatchObject({ kind: "live", last: { receivedAt: 1234 } });
  await clock.fire(2000);
  expect(published.at(-1)).toMatchObject({ kind: "stale", last: { receivedAt: 1234 } });
  await clock.fire(2000);
  expect(published.at(-1)).toEqual({ kind: "invalid" });
  poller.refresh();
  expect(clock.tasks.size).toBe(0);
  poller.stop();
});

it("never overlaps requests, times out stalled reads, and ignores completions after shutdown", async () => {
  const clock = pollingClock();
  const published: HuntOverlayConnection[] = [];
  let reads = 0;
  const signals: AbortSignal[] = [];
  const poller = createHuntOverlayPoller(
    "fixture",
    {
      read: (_secret, signal) =>
        new Promise((resolve) => {
          reads += 1;
          signals.push(signal);
          signal.addEventListener("abort", () => resolve({ kind: "failed" }), { once: true });
        }),
      schedule: clock.schedule,
      now: () => 100,
    },
    (connection) => published.push(connection),
  );
  poller.refresh();
  poller.refresh();
  expect(reads).toBe(1);
  await clock.fire(5000);
  expect(signals[0]?.aborted).toBe(true);
  expect(published.at(-1)).toEqual({ kind: "stale", last: null });
  await clock.fire(0);
  expect(reads).toBe(2);
  const before = published.length;
  poller.stop();
  await Promise.resolve();
  expect(signals[1]?.aborted).toBe(true);
  expect(published).toHaveLength(before);
  expect(clock.tasks.size).toBe(0);
});
