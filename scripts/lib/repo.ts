/**
 * Shared helpers for the guardrail scripts (arch-check.ts, file-size.ts, snap-diff.ts): the repo
 * root, its files, `cargo metadata` decoded at the boundary, Rust sources with comments and
 * literals blanked, and an exceptions-file reader.
 *
 * Runs on Node >= 22.18 (built-in type stripping, so erasable TypeScript only) and on Bun.
 */
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { Schema } from "effect";

export const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

/** A path relative to the repo root, with `/` separators on every platform. */
export const repoPath = (absolute: string): string => relative(root, absolute).split(sep).join("/");

export const readRepoFile = (path: string): string => readFileSync(join(root, path), "utf8");

/** Tracked files plus new ones git doesn't ignore, that exist on disk (repo-relative, `/`). */
export function repoFiles(): string[] {
  const out = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], {
    cwd: root,
    maxBuffer: 64 * 1024 * 1024,
  }).toString("utf8");
  return [...new Set(out.split("\0").filter((path) => path !== "" && existsSync(join(root, path))))].toSorted();
}

export const lineCount = (text: string): number => {
  if (text === "") return 0;
  const lines = text.split("\n").length;
  return text.endsWith("\n") ? lines - 1 : lines;
};

/**
 * The source with comments, strings and char literals replaced by spaces (newlines kept), so
 * patterns match code only and line numbers still line up.
 */
const blank = (text: string): string => text.replace(/[^\n]/g, " ");

export function stripRust(src: string): string {
  const out: string[] = [];
  let i = 0;
  while (i < src.length) {
    const rest = src.slice(i, i + 3);
    if (rest.startsWith("//")) {
      const end = src.indexOf("\n", i);
      const stop = end === -1 ? src.length : end;
      out.push(blank(src.slice(i, stop)));
      i = stop;
    } else if (rest.startsWith("/*")) {
      let depth = 0;
      let j = i;
      do {
        if (src.startsWith("/*", j)) {
          depth += 1;
          j += 2;
        } else if (src.startsWith("*/", j)) {
          depth -= 1;
          j += 2;
        } else j += 1;
      } while (depth > 0 && j < src.length);
      out.push(blank(src.slice(i, j)));
      i = j;
    } else if (/^b?r#*"/.test(src.slice(i, i + 260)) && !/[A-Za-z0-9_]/.test(src[i - 1] ?? "")) {
      const open = /^b?r(#*)"/.exec(src.slice(i, i + 260));
      const hashes = open?.[1] ?? "";
      const head = open?.[0].length ?? 2;
      const close = src.indexOf(`"${hashes}`, i + head);
      const stop = close === -1 ? src.length : close + 1 + hashes.length;
      out.push(blank(src.slice(i, stop)));
      i = stop;
    } else if (src[i] === '"' || (src[i] === "b" && src[i + 1] === '"' && !/[A-Za-z0-9_]/.test(src[i - 1] ?? ""))) {
      let j = src[i] === "b" ? i + 2 : i + 1;
      while (j < src.length && src[j] !== '"') j += src[j] === "\\" ? 2 : 1;
      out.push(blank(src.slice(i, j + 1)));
      i = j + 1;
    } else if (src[i] === "'") {
      // A char literal ('x', '\n', '\u{1F600}'), not a lifetime ('a) or a label.
      const char = /^'(?:\\(?:u\{[0-9A-Fa-f]{1,6}\}|x[0-9A-Fa-f]{2}|.)|[^\\'\n])'/u.exec(src.slice(i, i + 12));
      if (char) {
        out.push(blank(char[0]));
        i += char[0].length;
      } else {
        out.push("'");
        i += 1;
      }
    } else {
      out.push(src[i] ?? "");
      i += 1;
    }
  }
  return out.join("");
}

const Target = Schema.Struct({ kind: Schema.Array(Schema.String), src_path: Schema.String });
const Package = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  manifest_path: Schema.String,
  targets: Schema.Array(Target),
});
const DepKind = Schema.Struct({ kind: Schema.NullOr(Schema.String) });
const NodeDep = Schema.Struct({ pkg: Schema.String, dep_kinds: Schema.Array(DepKind) });
const ResolveNode = Schema.Struct({ id: Schema.String, deps: Schema.Array(NodeDep) });
const Metadata = Schema.Struct({
  packages: Schema.Array(Package),
  workspace_members: Schema.Array(Schema.String),
  resolve: Schema.Struct({ nodes: Schema.Array(ResolveNode) }),
  target_directory: Schema.String,
});

export type Metadata = typeof Metadata.Type;
export type Package = typeof Package.Type;

/** `cargo metadata` for the whole resolved graph (every feature, the locked versions). */
export function cargoMetadata(): Metadata {
  const raw = execFileSync(
    "cargo",
    ["metadata", "--format-version", "1", "--all-features", "--locked", "--manifest-path", join(root, "Cargo.toml")],
    { cwd: root, maxBuffer: 256 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"] },
  ).toString("utf8");
  return Schema.decodeUnknownSync(Metadata)(JSON.parse(raw));
}

export interface ExceptionLine {
  readonly line: number;
  readonly fields: readonly string[];
}

/** Non-blank lines of an exceptions file, split on whitespace, with `#` comments dropped. */
export function readExceptionLines(path: string): ExceptionLine[] {
  if (!existsSync(join(root, path))) return [];
  return readRepoFile(path)
    .split(/\r?\n/)
    .map((raw, index) => ({ line: index + 1, fields: (raw.split("#")[0] ?? "").trim().split(/\s+/).filter((f) => f !== "") }))
    .filter((entry) => entry.fields.length > 0);
}

/** Collects findings and prints them in one place, then exits non-zero if any is an error. */
export class Findings {
  readonly #errors: string[] = [];
  readonly #warnings: string[] = [];
  readonly #notes: string[] = [];
  readonly #name: string;

  constructor(name: string) {
    this.#name = name;
  }

  error(message: string): void {
    this.#errors.push(message);
  }

  warn(message: string): void {
    this.#warnings.push(message);
  }

  note(message: string): void {
    this.#notes.push(message);
  }

  /** Prints everything and returns the exit code: 1 with errors, else 0. */
  finish(): number {
    for (const note of this.#notes) console.log(`  note   ${note}`);
    for (const warning of this.#warnings) console.log(`  warn   ${warning}`);
    for (const error of this.#errors) console.error(`  ERROR  ${error}`);
    const summary = `${this.#name}: ${this.#errors.length} error(s), ${this.#warnings.length} warning(s)`;
    if (this.#errors.length > 0) console.error(summary);
    else console.log(summary);
    return this.#errors.length > 0 ? 1 : 0;
  }
}
