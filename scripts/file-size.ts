/**
 * Rust file-size ratchet (docs/architecture-plan.md §11, rule 6) over every .rs file under
 * apps/, modules/ and crates/:
 *   - a warning above 800 lines;
 *   - an error above 1,500, unless scripts/file-size-exceptions.txt gives the file a ceiling
 *     (`<path> <ceiling>`). Ceilings only go down: a listed file must not grow past its ceiling,
 *     an entry whose file shrank must be lowered, and one at or under 1,500 lines must go.
 *
 * Usage: node scripts/file-size.ts [--update]   (--update lowers ceilings to today's counts and
 * drops entries no longer needed; it never raises one)
 */
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { Findings, lineCount, readExceptionLines, readRepoFile, repoFiles, root } from "./lib/repo.ts";

const WARN = 800;
const ERROR = 1500;
const EXCEPTIONS = "scripts/file-size-exceptions.txt";
const update = process.argv.includes("--update");

const findings = new Findings("file-size");
const ceilings = new Map<string, { ceiling: number; line: number }>();
for (const { line, fields } of readExceptionLines(EXCEPTIONS)) {
  const [path, raw] = fields;
  const ceiling = Number(raw);
  if (fields.length !== 2 || path === undefined || !Number.isInteger(ceiling)) {
    findings.error(`${EXCEPTIONS}:${line}: expected \`<path> <ceiling>\``);
    continue;
  }
  ceilings.set(path, { ceiling, line });
}

const sizes = new Map<string, number>();
for (const file of repoFiles().filter((f) => /^(apps|modules|crates)\/.+\.rs$/.test(f))) {
  sizes.set(file, lineCount(readRepoFile(file)));
}

const kept = new Map<string, number>();
for (const [file, lines] of sizes) {
  const entry = ceilings.get(file);
  if (lines > ERROR) {
    if (!entry) {
      findings.error(`${file}: ${lines} lines, above ${ERROR}; split it (by concern, into a folder or a crate)`);
    } else if (lines > entry.ceiling) {
      findings.error(`${file}: ${lines} lines, above its ceiling of ${entry.ceiling} (${EXCEPTIONS}:${entry.line}); ceilings only go down, so split what grew`);
      kept.set(file, entry.ceiling);
    } else {
      if (lines < entry.ceiling) {
        const message = `${file}: ${lines} lines, under its ceiling of ${entry.ceiling}: lower ${EXCEPTIONS}:${entry.line} to ${lines}`;
        if (update) findings.note(`lowered: ${message}`);
        else findings.error(`${message} (or run with --update)`);
      }
      findings.warn(`${file}: ${lines} lines (ceiling ${entry.ceiling}; aim for under ${WARN})`);
      kept.set(file, update ? lines : entry.ceiling);
    }
  } else if (lines > WARN) {
    findings.warn(`${file}: ${lines} lines, above ${WARN}`);
  }
}
for (const [file, { line }] of ceilings) {
  if (kept.has(file)) continue;
  const lines = sizes.get(file);
  const why = lines === undefined ? "the file is gone" : `it has ${lines} lines, within ${ERROR}`;
  if (update) findings.note(`dropped ${file}: ${why}`);
  else findings.error(`${EXCEPTIONS}:${line}: ${file} no longer needs a ceiling (${why}); delete the entry (or run with --update)`);
}

if (update) {
  const header = [
    "# <path> <ceiling>: line ceilings for Rust files above 1,500 lines (scripts/file-size.ts).",
    "# Ceilings only go down. Refresh with `node scripts/file-size.ts --update`.",
  ];
  const body = [...kept].toSorted(([a], [b]) => a.localeCompare(b)).map(([file, ceiling]) => `${file} ${ceiling}`);
  writeFileSync(join(root, EXCEPTIONS), `${[...header, ...body].join("\n")}\n`);
}
process.exit(findings.finish());
