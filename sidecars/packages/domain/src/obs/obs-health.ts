import { z } from "zod";

/** `GetStreamStatus`, as OBS reports it. */
export type ObsStreamStatus = {
  readonly outputActive: boolean;
  readonly outputReconnecting: boolean;
  readonly outputTimecode: string;
  readonly outputDuration: number;
  readonly outputCongestion: number;
  readonly outputBytes: number;
  readonly outputSkippedFrames: number;
  readonly outputTotalFrames: number;
};

/** `GetStats`, as OBS reports it. */
export type ObsStats = {
  readonly cpuUsage: number;
  readonly memoryUsage: number;
  readonly activeFps: number;
  readonly averageFrameRenderTime: number;
  readonly renderSkippedFrames: number;
  readonly renderTotalFrames: number;
  readonly outputSkippedFrames: number;
  readonly outputTotalFrames: number;
};

/** One poll: both reads and when the service received them (milliseconds on the service's clock). */
export type ObsSample = {
  readonly at: number;
  readonly stream: ObsStreamStatus;
  readonly stats: ObsStats;
};

/** Bitrate readings kept for the sparkline (two seconds apart while watched: about two minutes). */
export const obsHistoryLimit = 60;
/** A longer gap (nobody watching) averages too much to call a current bitrate. */
export const obsBitrateMaxGapMs = 10_000;

export const obsHealthSchema = z.enum(["offline", "good", "warning", "bad"]);
export type ObsHealth = z.infer<typeof obsHealthSchema>;

export const obsFramesViewSchema = z.object({
  frames: z.number().int().nonnegative(),
  total: z.number().int().nonnegative(),
  percent: z.number().nonnegative(),
  /** `12 (0.10%)`. */
  label: z.string(),
});
export type ObsFramesView = z.infer<typeof obsFramesViewSchema>;

/** The latest poll, formatted by the service; the client shows it as is. */
export const obsStreamViewSchema = z.object({
  live: z.boolean(),
  reconnecting: z.boolean(),
  /** `1:02:03` while live, `Offline` otherwise. */
  uptime: z.string(),
  bitrateKbps: z.number().nonnegative().nullable(),
  /** `6,012 kbps`, or `—` before two readings. */
  bitrate: z.string(),
  /** Frames dropped on the way to the streaming server (network). */
  dropped: obsFramesViewSchema,
  /** Frames the encoder skipped (encoder overloaded). */
  skipped: obsFramesViewSchema,
  /** Frames missed while rendering (GPU or scene too heavy). */
  lagged: obsFramesViewSchema,
  congestion: z.string(),
  cpu: z.string(),
  fps: z.string(),
  renderTime: z.string(),
  memory: z.string(),
  health: obsHealthSchema,
  /** What `health` is about, in a few words. */
  healthLabel: z.string(),
});
export type ObsStreamView = z.infer<typeof obsStreamViewSchema>;

const whole = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const oneDecimal = new Intl.NumberFormat("en-US", {
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});
const twoDecimals = new Intl.NumberFormat("en-US", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 2,
});

const finite = (value: number) => (Number.isFinite(value) && value > 0 ? value : 0);

function frames(skipped: number, total: number): ObsFramesView {
  const missed = Math.round(finite(skipped));
  const all = Math.round(finite(total));
  const percent = all === 0 ? 0 : (missed / all) * 100;
  return {
    frames: missed,
    total: all,
    percent,
    label: `${whole.format(missed)} (${twoDecimals.format(percent)}%)`,
  };
}

type ObsHealthSummary = Pick<ObsStreamView, "health" | "healthLabel">;
type ObsFrameViews = Pick<ObsStreamView, "dropped" | "skipped" | "lagged">;

function uptime(ms: number): string {
  const seconds = Math.floor(finite(ms) / 1000);
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  const rest = seconds % 60;
  return `${hours}:${String(minutes).padStart(2, "0")}:${String(rest).padStart(2, "0")}`;
}

/** The worst problem first; a stream that is live and fine is `good`. */
function health(
  stream: ObsStreamStatus,
  stats: ObsStats,
  kbps: number | null,
  views: ObsFrameViews,
): ObsHealthSummary {
  if (!stream.outputActive) return { health: "offline", healthLabel: "Offline" };
  if (stream.outputReconnecting) return { health: "bad", healthLabel: "Reconnecting" };
  if (kbps === 0) return { health: "bad", healthLabel: "No data leaving OBS" };
  if (views.dropped.percent >= 5 || stream.outputCongestion >= 0.5)
    return { health: "bad", healthLabel: "Dropping frames" };
  if (views.skipped.percent >= 5) return { health: "bad", healthLabel: "Encoder overloaded" };
  if (views.dropped.percent >= 1 || stream.outputCongestion >= 0.2)
    return { health: "warning", healthLabel: "Network congestion" };
  if (views.skipped.percent >= 1) return { health: "warning", healthLabel: "Encoder struggling" };
  if (views.lagged.percent >= 1) return { health: "warning", healthLabel: "Rendering lag" };
  if (stats.cpuUsage >= 90) return { health: "warning", healthLabel: "High CPU" };
  return { health: "good", healthLabel: "Healthy" };
}

export const ObsHealthView = {
  /**
   * Kilobits per second between two readings of the same stream, from the bytes it sent. Unknown across a stream
   * restart (bytes went down), a gap longer than `obsBitrateMaxGapMs`, or while offline.
   */
  bitrate(previous: ObsSample | null, next: ObsSample): number | null {
    if (!previous || !previous.stream.outputActive || !next.stream.outputActive) return null;
    const elapsed = next.at - previous.at;
    const sent = next.stream.outputBytes - previous.stream.outputBytes;
    if (elapsed <= 0 || elapsed > obsBitrateMaxGapMs || sent < 0) return null;
    // bytes × 8 bits / 1000 per kilobit, over ms / 1000: bytes × 8 / ms.
    return (sent * 8) / elapsed;
  },
  /** Appends a reading, keeping the newest `limit`. */
  record(history: readonly number[], kbps: number, limit = obsHistoryLimit): readonly number[] {
    return [...history, kbps].slice(-limit);
  },
  view(sample: ObsSample, kbps: number | null): ObsStreamView {
    const { stream, stats } = sample;
    const views: ObsFrameViews = {
      dropped: frames(stream.outputSkippedFrames, stream.outputTotalFrames),
      skipped: frames(stats.outputSkippedFrames, stats.outputTotalFrames),
      lagged: frames(stats.renderSkippedFrames, stats.renderTotalFrames),
    };
    return {
      live: stream.outputActive,
      reconnecting: stream.outputReconnecting,
      uptime: stream.outputActive ? uptime(stream.outputDuration) : "Offline",
      bitrateKbps: kbps,
      bitrate: kbps === null ? "—" : `${whole.format(kbps)} kbps`,
      ...views,
      congestion: `${whole.format(finite(stream.outputCongestion) * 100)}%`,
      cpu: `${oneDecimal.format(finite(stats.cpuUsage))}%`,
      fps: twoDecimals.format(finite(stats.activeFps)),
      renderTime: `${oneDecimal.format(finite(stats.averageFrameRenderTime))} ms`,
      memory: `${whole.format(finite(stats.memoryUsage))} MB`,
      ...health(stream, stats, kbps, views),
    };
  },
} as const;
