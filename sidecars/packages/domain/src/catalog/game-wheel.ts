const normalize = (degrees: number) => ((degrees % 360) + 360) % 360;

/** Angles are clockwise from the top pointer; the chosen segment must own the final landing. */
export const GameWheel = {
  durationMs: 6200,
  normalize,
  landing(from: number, count: number, winner: number, turns: number, fraction: number): number {
    const target = normalize(360 - ((winner + fraction) * 360) / count);
    return from + turns * 360 + normalize(target - normalize(from));
  },
  segmentAt(rotation: number, count: number): number {
    return Math.min(count - 1, Math.floor(normalize(-rotation) / (360 / count)));
  },
  position(from: number, to: number, progress: number): number {
    const time = Math.min(1, Math.max(0, progress));
    return from + (to - from) * (1 - (1 - time) ** 4);
  },
} as const;
