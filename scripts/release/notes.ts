/**
 * Takes `stream`-scoped entries out of the viewer's release notes, which release-please can't do
 * (its changelog sections go by type). Remove it when the streamer tools ship.
 *
 * Usage:
 *   node scripts/release/notes.ts hide-stream <file>             rewrites <file> without them
 *   node scripts/release/notes.ts section <version> <CHANGELOG.md> prints that version's notes
 */
import { readFileSync, writeFileSync } from "node:fs";
import { hideStream, section } from "./changelog.ts";

function fail(message: string): never {
  console.error(`notes: ${message}`);
  process.exit(1);
}

const [command, ...args] = process.argv.slice(2);
if (command === "hide-stream" && args[0] !== undefined) {
  const file = args[0];
  writeFileSync(file, hideStream(readFileSync(file, "utf8")));
} else if (command === "section" && args[0] !== undefined && args[1] !== undefined) {
  const found = section(readFileSync(args[1], "utf8"), args[0]);
  if (found === null) fail(`${args[1]} has no section for ${args[0]}`);
  console.log(hideStream(found));
} else {
  fail("usage: notes.ts hide-stream <file> | notes.ts section <version> <CHANGELOG.md>");
}
