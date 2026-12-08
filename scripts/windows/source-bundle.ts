/**
 * What a Sentry source bundle (`sentry-cli debug-files bundle-sources`) collected, by where each
 * file was on the build machine, so the Windows build can refuse to ship sources from anywhere but
 * the places it expects (this repository, Cargo's crates, the toolchains' headers).
 */
import { Schema } from "effect";

/** A folder sources may come from, and what to call it. */
export interface Root {
  readonly label: string;
  readonly folder: string;
}

const Manifest = Schema.fromJsonString(Schema.Struct({ files: Schema.Record(Schema.String, Schema.Struct({ path: Schema.String })) }));

/** The original paths of the files in a source bundle's `manifest.json`. Throws on another shape. */
export function bundledPaths(manifest: string): string[] {
  return Object.values(Schema.decodeUnknownSync(Manifest)(manifest).files).map((file) => file.path);
}

/** A Windows path as compared: backslashes, lowercase, no trailing backslash. */
const normal = (path: string): string => path.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase();

export interface Sorted {
  /** How many files came from each root, in the roots' order. */
  readonly counts: ReadonlyArray<{ readonly label: string; readonly files: number }>;
  /** Files under none of the roots. */
  readonly outside: readonly string[];
}

/** `paths` (Windows paths) by the first root each is under. */
export function sortByRoot(paths: readonly string[], roots: readonly Root[]): Sorted {
  const counts = roots.map((root) => ({ label: root.label, files: 0 }));
  const outside: string[] = [];
  for (const path of paths) {
    const count = counts[roots.findIndex((root) => normal(path).startsWith(`${normal(root.folder)}\\`))];
    if (count === undefined) outside.push(path);
    else count.files += 1;
  }
  return { counts, outside };
}
