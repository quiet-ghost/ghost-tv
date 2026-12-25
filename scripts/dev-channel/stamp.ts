/**
 * Writes a dev build's version into this checkout: Cargo.toml's [workspace.package] version and
 * the workspace's packages in Cargo.lock (those without a `source`, at the old version), so a
 * `--locked` build takes it. Never committed.
 *
 * Usage, in the workspace's root: node scripts/dev-channel/stamp.ts <0.0.0-dev-N[-test]>
 */
import { readFileSync, writeFileSync } from "node:fs";
import { parseDevVersion } from "./version.ts";

function fail(message: string): never {
  console.error(`::error::stamp: ${message}. Nothing was written.`);
  process.exit(1);
}

const version = process.argv[2] ?? "";
if (parseDevVersion(version) === null) fail(`"${version}" isn't a dev version (0.0.0-dev-N or 0.0.0-dev-N-test); release versions are release-please's to write`);

const read = (path: string): string => {
  try {
    return readFileSync(path, "utf8");
  } catch (error) {
    return fail(`${path} can't be read (${String(error)}); run this in the workspace's root`);
  }
};

// Line endings are kept: a Windows checkout may have CRLF.
let old = "";
let found = 0;
const manifest = read("Cargo.toml")
  .split(/(?=^\[)/m)
  .map((table) => {
    if (!/^\[workspace\.package\][ \t]*\r?$/m.test(table)) return table;
    return table.replace(/^(version[ \t]*=[ \t]*")([^"]*)(")/gm, (_all, before: string, was: string, after: string) => {
      old = was;
      found += 1;
      return `${before}${version}${after}`;
    });
  })
  .join("");
if (found !== 1) fail(`Cargo.toml has ${found} version lines in [workspace.package], expected one`);

const stamped: string[] = [];
let lock = read("Cargo.lock")
  .split(/(?=^\[\[package\]\])/m)
  .map((entry) => {
    const name = /^name = "([^"]+)"/m.exec(entry)?.[1];
    const line = /^version = "([^"]+)"/m.exec(entry);
    if (name === undefined || line?.[1] !== old || /^source = /m.test(entry)) return entry;
    stamped.push(name);
    return entry.replace(line[0], () => `version = "${version}"`);
  })
  .join("");
if (stamped.length === 0) fail(`Cargo.lock has no workspace package at ${old}, Cargo.toml's version`);
// Cargo writes "name version" where a dependency's name alone is ambiguous.
for (const name of stamped) lock = lock.replaceAll(`"${name} ${old}"`, `"${name} ${version}"`);

writeFileSync("Cargo.toml", manifest);
writeFileSync("Cargo.lock", lock);
console.log(`stamp: Cargo.toml's workspace version ${old} -> ${version}`);
console.log(`stamp: Cargo.lock: ${stamped.join(", ")}`);
