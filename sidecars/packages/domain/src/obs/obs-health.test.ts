import { describe, expect, it } from "bun:test";
import { ObsHealthView, obsHistoryLimit } from "./obs-health.ts";
import type { ObsSample, ObsStats, ObsStreamStatus } from "./obs-health.ts";

const stream: ObsStreamStatus = {
  outputActive: true,
  outputReconnecting: false,
  outputTimecode: "01:02:03.000",
  outputDuration: 3_723_000,
  outputCongestion: 0.04,
  outputBytes: 1_000_000,
  outputSkippedFrames: 12,
  outputTotalFrames: 10_000,
};
const stats: ObsStats = {
  cpuUsage: 12.34,
  memoryUsage: 512.4,
  activeFps: 60,
  averageFrameRenderTime: 1.42,
  renderSkippedFrames: 0,
  renderTotalFrames: 10_000,
  outputSkippedFrames: 0,
  outputTotalFrames: 10_000,
};
const sample = (at: number, change: Partial<ObsStreamStatus> = {}): ObsSample => ({
  at,
  stream: { ...stream, ...change },
  stats,
});

describe("bitrate", () => {
  it("is kilobits per second from the bytes sent between two readings", () => {
    // 1.5 MB in 2 s = 12,000,000 bits / 2 s = 6,000 kbps.
    expect(ObsHealthView.bitrate(sample(0), sample(2_000, { outputBytes: 2_500_000 }))).toBe(6_000);
  });

  it("is unknown without a previous reading, across a restart, a long gap, or offline", () => {
    expect(ObsHealthView.bitrate(null, sample(0))).toBeNull();
    expect(ObsHealthView.bitrate(sample(0), sample(2_000, { outputBytes: 10 }))).toBeNull();
    expect(ObsHealthView.bitrate(sample(0), sample(60_000, { outputBytes: 9_000_000 }))).toBeNull();
    expect(
      ObsHealthView.bitrate(sample(0), sample(2_000, { outputActive: false, outputBytes: 2e6 })),
    ).toBeNull();
    expect(ObsHealthView.bitrate(sample(2_000), sample(2_000))).toBeNull();
  });

  it("never goes negative", () => {
    for (const [before, after, ms] of [
      [0, 0, 1],
      [5e9, 1, 2_000],
      [1, 5e9, 20_000],
      [7, 7, 9_999],
    ] as const) {
      const kbps = ObsHealthView.bitrate(
        sample(0, { outputBytes: before }),
        sample(ms, { outputBytes: after }),
      );
      expect(kbps === null || kbps >= 0).toBe(true);
    }
  });
});

it("keeps only the newest readings", () => {
  let history: readonly number[] = [];
  for (let reading = 0; reading < obsHistoryLimit + 15; reading++)
    history = ObsHealthView.record(history, reading);
  expect(history).toHaveLength(obsHistoryLimit);
  expect(history[0]).toBe(15);
  expect(history.at(-1)).toBe(obsHistoryLimit + 14);
});

describe("view", () => {
  it("formats every figure the client shows", () => {
    expect(ObsHealthView.view(sample(0), 6_012.4)).toEqual({
      live: true,
      reconnecting: false,
      uptime: "1:02:03",
      bitrateKbps: 6_012.4,
      bitrate: "6,012 kbps",
      dropped: { frames: 12, total: 10_000, percent: 0.12, label: "12 (0.12%)" },
      skipped: { frames: 0, total: 10_000, percent: 0, label: "0 (0.00%)" },
      lagged: { frames: 0, total: 10_000, percent: 0, label: "0 (0.00%)" },
      congestion: "4%",
      cpu: "12.3%",
      fps: "60.00",
      renderTime: "1.4 ms",
      memory: "512 MB",
      health: "good",
      healthLabel: "Healthy",
    });
  });

  it("names the worst problem", () => {
    expect(ObsHealthView.view(sample(0, { outputActive: false }), null)).toMatchObject({
      uptime: "Offline",
      bitrate: "—",
      health: "offline",
    });
    expect(ObsHealthView.view(sample(0, { outputReconnecting: true }), 10)).toMatchObject({
      health: "bad",
      healthLabel: "Reconnecting",
    });
    expect(ObsHealthView.view(sample(0, { outputSkippedFrames: 600 }), 6_000)).toMatchObject({
      health: "bad",
      healthLabel: "Dropping frames",
    });
    expect(ObsHealthView.view(sample(0, { outputCongestion: 0.3 }), 6_000)).toMatchObject({
      health: "warning",
      healthLabel: "Network congestion",
    });
    expect(ObsHealthView.view(sample(0), 0)).toMatchObject({ health: "bad" });
  });

  it("reports no frames as zero percent", () => {
    expect(
      ObsHealthView.view(sample(0, { outputSkippedFrames: 0, outputTotalFrames: 0 }), null).dropped,
    ).toEqual({ frames: 0, total: 0, percent: 0, label: "0 (0.00%)" });
  });
});
