import { readFileSync } from "node:fs";
import { SourceMap, type SourceMapping } from "node:module";

/**
 * Stack frames in the worker's bundle (dist/*.js, built by build.ts) at their places in the
 * sources, for youtube-failure-diagnostic.ts. Under --enable-source-maps (reports on, or a
 * development build: apps/desktop/src/telemetry/mod.rs) Node maps stack traces itself, at a cost to every
 * start; without it, a frame in the bundle reads that file's source map here, once, the first
 * time a diagnostic needs it.
 */

/** The bundle's folder (from the sources, src/, which has no source maps). */
const BUNDLE = new URL(".", import.meta.url).href;
const FRAME_POSITION = /(file:\/\/\/[^\s()]+\.js):([0-9]+):([0-9]+)/u;
/** Each bundle file's source map, or null when it has none that reads. */
const maps = new Map<string, SourceMap | null>();

function isMapping(entry: ReturnType<SourceMap["findEntry"]>): entry is SourceMapping {
  return "originalSource" in entry;
}

function sourceMap(file: string): SourceMap | null {
  const known = maps.get(file);
  if (known !== undefined) return known;
  let map: SourceMap | null = null;
  try {
    map = new SourceMap(JSON.parse(readFileSync(new URL(`${file}.map`), "utf8")));
  } catch {
    // No map, or one that doesn't read: the frame keeps its bundle position.
  }
  maps.set(file, map);
  return map;
}

export const BundlePositions = {
  /** `frame` with its bundle position (file:///…/dist/main.js:L:C) as its source's; other frames as they are. */
  frame(frame: string): string {
    return frame.replace(FRAME_POSITION, (whole, file: string, line: string, column: string) => {
      if (!file.startsWith(BUNDLE)) return whole;
      const entry = sourceMap(file)?.findEntry(Number(line) - 1, Number(column) - 1) ?? {};
      if (!isMapping(entry)) return whole;
      return `${new URL(entry.originalSource, file).href}:${entry.originalLine + 1}:${entry.originalColumn + 1}`;
    });
  },
} as const;
