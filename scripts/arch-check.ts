/**
 * Workspace architecture guardrails (docs/architecture-plan.md §11). Reads `cargo metadata` and
 * the sources; prints every finding, then exits 1 if any is an error.
 *
 *   1. Dependencies only go down (apps → modules → crates), resolved transitively over normal and
 *      build edges, with no cycles.
 *   2. No module depends on another module, even transitively (exceptions:
 *      scripts/arch-check-exceptions.txt, `module-dep <from> -> <to>`).
 *   3. Isolation: ghost-kernel reaches only rune; ghost-ui no player, stream or Twitch crate;
 *      twitch-core, media-core and stream-contract no rune crate (`isolation <from> -> <to>`).
 *   4. Unsafe: every crate root forbids unsafe_code except those in scripts/unsafe-allowlist.txt,
 *      which allow it, stay within their `unsafe` ceiling, and are the only ones that may
 *      `allow(unsafe_code)` at all.
 *   5. An app's src/ has at most 10 top-level .rs files (ceilings below only go down), and the
 *      kernel's `Shell` struct never gains fields.
 *   6. File size: scripts/file-size.ts.
 *   7. No `use crate::*` in apps/.
 *   8. One Rune source (ghost-tv's fork) and full rev across every manifest's dependencies and
 *      patches, and in Cargo.lock.
 *   9. modules/<id> is the package ghost-module-<id>; every Cargo.toml under apps/, modules/ and
 *      crates/ is a workspace member; every module is listed in an app's src/modules.rs.
 *  10. Tests stay: nothing here limits tests.
 *  11. Every module has its own clippy.toml that denies std::thread::sleep (and the blocking calls
 *      beside it): module code runs on the UI thread. The transitional stream-legacy, whose workers
 *      block on threads of their own, is excepted (`transitional <package>`).
 *
 * Usage: node scripts/arch-check.ts
 */
import { existsSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import {
  Findings,
  cargoMetadata,
  readExceptionLines,
  readRepoFile,
  repoFiles,
  repoPath,
  root,
  stripRust,
} from "./lib/repo.ts";
import type { Package } from "./lib/repo.ts";

/** Top-level .rs files allowed in an app's src/: the default, or an app's own ceiling (above it while
 * code moves out, or below it to lock in a move); ceilings only go down. */
const APP_ROOT_FILES_DEFAULT = 10;
const APP_ROOT_FILES_CEILING = new Map([["apps/desktop", 9]]);
/** `Shell`'s fields (plan §3: kernel, nav, toasts, env). Ceilings only go down. */
const SHELL_FIELD_CEILING = 4;

const EXCEPTIONS = "scripts/arch-check-exceptions.txt";
const UNSAFE_ALLOWLIST = "scripts/unsafe-allowlist.txt";

/** Where Rune comes from (docs/rune-fork.md). */
const RUNE_REPO = "quiet-ghost/rune";
/** A GitHub `<owner>/rune` URL, whoever the owner; not `opencode-rune` or `rune-kit`. */
const RUNE_URL = /github\.com\/([\w.-]+\/rune)(?:\.git)?(?![\w.-])/i;

/** Crates kept apart from parts of the graph (rule 3); a reachable package matching is an error. */
const ISOLATION = new Map<string, { why: string; forbidden: (name: string, isMember: boolean) => boolean }>([
  ["ghost-kernel", {
    why: "ghost-kernel depends only on rune",
    forbidden: (name, isMember) => isMember || name === "rune-kit" || name === "rune-theme-opencode",
  }],
  ["ghost-ui", {
    why: "ghost-ui has no player, stream or Twitch dependency",
    forbidden: (name) => ["ghost-player", "mpv-surface"].includes(name) || /^(stream|twitch)-/.test(name) || name.startsWith("ghost-module-"),
  }],
  ...["twitch-core", "media-core", "stream-contract"].map((name) => [name, {
    why: `${name} is headless: no rune crate`,
    forbidden: (dep: string) => dep === "rune" || dep.startsWith("rune-"),
  }] as const),
]);

type Tier = "app" | "module" | "crate";
const RANK = new Map<Tier, number>([["crate", 1], ["module", 2], ["app", 3]]);

interface Member {
  readonly pkg: Package;
  readonly dir: string;
  readonly tier: Tier | null;
}

const findings = new Findings("arch-check");
const files = repoFiles();

// ── Rule 8 first: a wrong rune source or a mixed rev fails before cargo resolves (and fetches) anything. ──
checkRuneRevs();

const meta = cargoMetadata();
const memberIds = new Set(meta.workspace_members);
const packages = new Map(meta.packages.map((pkg) => [pkg.id, pkg]));
const members = new Map<string, Member>();
for (const id of memberIds) {
  const pkg = packages.get(id);
  if (!pkg) continue;
  const dir = dirname(repoPath(pkg.manifest_path));
  const tier: Tier | null = dir.startsWith("apps/") ? "app" : dir.startsWith("modules/") ? "module" : dir.startsWith("crates/") ? "crate" : null;
  if (tier === null) findings.error(`${dir}: workspace members live under apps/, modules/ or crates/ (${pkg.name} is elsewhere)`);
  members.set(id, { pkg, dir, tier });
}
const edges = new Map<string, string[]>();
for (const node of meta.resolve.nodes) {
  edges.set(node.id, node.deps.filter((dep) => dep.dep_kinds.some((k) => k.kind === null || k.kind === "build")).map((dep) => dep.pkg));
}
const nameOf = (id: string): string => packages.get(id)?.name ?? id;

/** Every package `from` reaches over normal and build edges, with the first path found. */
function reachable(from: string): Map<string, string[]> {
  const seen = new Map<string, string[]>([[from, [nameOf(from)]]]);
  const queue = [from];
  for (let id = queue.shift(); id !== undefined; id = queue.shift()) {
    const path = seen.get(id) ?? [];
    for (const next of edges.get(id) ?? []) {
      if (seen.has(next)) continue;
      seen.set(next, [...path, nameOf(next)]);
      queue.push(next);
    }
  }
  seen.delete(from);
  return seen;
}

const exceptions = loadExceptions();
const excepted = (rule: string, from: string, to: string): boolean => {
  const entry = exceptions.get(`${rule} ${from} -> ${to}`);
  if (entry) entry.used = true;
  return entry !== undefined;
};

for (const [id, member] of members) {
  const reach = reachable(id);
  for (const [target, path] of reach) {
    const other = members.get(target);
    const via = path.join(" → ");
    // Rule 1: never upward.
    if (other?.tier && member.tier && (RANK.get(other.tier) ?? 0) > (RANK.get(member.tier) ?? 0)) {
      findings.error(`rule 1: ${member.pkg.name} (${member.tier}) depends on ${other.pkg.name} (${other.tier}), which is a higher tier: ${via}`);
    }
    // Rule 2: no module → module.
    if (member.tier === "module" && other?.tier === "module" && !excepted("module-dep", member.pkg.name, other.pkg.name)) {
      findings.error(`rule 2: module ${member.pkg.name} depends on module ${other.pkg.name} (${via}); share code through a crates/ crate or an intent instead`);
    }
    // Rule 3: isolation.
    const isolation = ISOLATION.get(member.pkg.name);
    const name = nameOf(target);
    // Reported where the path enters the forbidden part of the graph, not for everything past it.
    const entering = (path[path.length - 2] ?? "") === member.pkg.name
      || !isolation?.forbidden(path[path.length - 2] ?? "", [...members.values()].some((m) => m.pkg.name === path[path.length - 2]));
    if (isolation?.forbidden(name, other !== undefined) && entering && !excepted("isolation", member.pkg.name, name)) {
      findings.error(`rule 3: ${isolation.why}, but it reaches ${name}: ${via}`);
    }
  }
}

// Rule 1b: no cycles among workspace members.
{
  const state = new Map<string, "open" | "done">();
  const visit = (id: string, stack: string[]): void => {
    state.set(id, "open");
    for (const next of edges.get(id) ?? []) {
      if (!members.has(next)) continue;
      const seen = state.get(next);
      if (seen === "open") findings.error(`rule 1: dependency cycle: ${[...stack, next].map(nameOf).join(" → ")}`);
      else if (seen === undefined) visit(next, [...stack, next]);
    }
    state.set(id, "done");
  };
  for (const id of members.keys()) if (!state.has(id)) visit(id, [id]);
}

checkUnsafe();
checkAppRoot();
checkWildcards();
checkModules();
checkModuleClippy();

for (const [key, entry] of exceptions) {
  if (!entry.used) findings.error(`${EXCEPTIONS}:${entry.line}: \`${key}\` matches no dependency any more; delete it`);
}
process.exit(findings.finish());

function loadExceptions(): Map<string, { line: number; used: boolean }> {
  const map = new Map<string, { line: number; used: boolean }>();
  for (const { line, fields } of readExceptionLines(EXCEPTIONS)) {
    if (fields[0] === "transitional") {
      if (fields.length !== 2) findings.error(`${EXCEPTIONS}:${line}: expected \`transitional <package>  # reason\``);
      else map.set(`transitional ${fields[1]}`, { line, used: false });
      continue;
    }
    const [rule, from, arrow, to] = fields;
    if (fields.length !== 4 || arrow !== "->" || !["module-dep", "isolation"].includes(rule ?? "")) {
      findings.error(`${EXCEPTIONS}:${line}: expected \`module-dep|isolation <from> -> <to>  # reason\` or \`transitional <package>  # reason\``);
      continue;
    }
    map.set(`${rule} ${from} -> ${to}`, { line, used: false });
  }
  return map;
}

function checkRuneRevs(): void {
  const errors: string[] = [];
  const revs = new Map<string, string[]>();
  const checkSource = (repo: string, where: string): void => {
    if (repo !== RUNE_REPO) errors.push(`${where}: found ${repo}, but Rune comes from the fork ${RUNE_REPO} (docs/rune-fork.md)`);
  };
  let rootHasRune = false;
  for (const manifest of files.filter((f) => f === "Cargo.toml" || f.endsWith("/Cargo.toml"))) {
    readRepoFile(manifest).split(/\r?\n/).forEach((raw, index) => {
      const line = raw.split("#")[0] ?? "";
      const repo = RUNE_URL.exec(line)?.[1];
      if (repo === undefined) return;
      if (manifest === "Cargo.toml") rootHasRune = true;
      const rev = /\brev\s*=\s*"([^"]+)"/.exec(line)?.[1];
      const where = `${manifest}:${index + 1}`;
      checkSource(repo, where);
      if (rev === undefined) errors.push(`${where}: ${repo} must be pinned with \`rev = "…"\` (not a branch or tag)`);
      // Left out of the one-rev comparison, which would report it a second time.
      else if (!/^[0-9a-f]{40}$/.test(rev)) errors.push(`${where}: found rev = "${rev}", but ${repo} must be pinned at a full 40-character rev`);
      else revs.set(rev, [...(revs.get(rev) ?? []), where]);
    });
  }
  // A check that matched nothing would otherwise pass.
  if (!rootHasRune) errors.push(`Cargo.toml: no Rune entry found; Rune comes from the fork ${RUNE_REPO} (docs/rune-fork.md)`);
  const lock = existsSync(join(root, "Cargo.lock")) ? readRepoFile("Cargo.lock") : "";
  // Every crate repeats its source line; report each source once.
  const sources = new Set([...lock.matchAll(/^source = "git\+([^"]+)"/gm)].map((match) => match[1] ?? ""));
  for (const source of sources) {
    const repo = RUNE_URL.exec(source)?.[1];
    if (repo === undefined) continue;
    checkSource(repo, "Cargo.lock");
    const rev = /\?rev=([^#&]+)/.exec(source)?.[1];
    if (rev === undefined) {
      errors.push(`Cargo.lock: ${repo} is locked without a rev (${source})`);
      continue;
    }
    if (!revs.has(rev)) revs.set(rev, ["Cargo.lock"]);
  }
  if (revs.size > 1) {
    const list = [...revs].map(([rev, where]) => `${rev} (${where.join(", ")})`).join("; ");
    errors.push(`one Rune rev across every dependency and patch, found ${revs.size}: ${list}`);
  }
  if (lock.split("[[").some((block) => block.startsWith("patch.unused]]") && RUNE_URL.test(block))) {
    errors.push("Cargo.lock lists an unused rune patch: a [patch.crates-io] entry no longer matches the rune rev's crate");
  }
  for (const error of errors) findings.error(`rule 8: ${error}`);
  if (errors.length > 0) process.exit(findings.finish());
}

function checkUnsafe(): void {
  const allow = new Map<string, { ceiling: number; line: number }>();
  for (const { line, fields } of readExceptionLines(UNSAFE_ALLOWLIST)) {
    const [dir, ceiling] = fields;
    const count = Number(ceiling);
    if (fields.length !== 2 || dir === undefined || !Number.isInteger(count) || count < 1) {
      findings.error(`${UNSAFE_ALLOWLIST}:${line}: expected \`<crate dir> <unsafe ceiling>  # reason\``);
      continue;
    }
    allow.set(dir, { ceiling: count, line });
  }
  const dirs = new Set([...members.values()].map((m) => m.dir));
  for (const [dir, { line }] of allow) {
    if (!dirs.has(dir)) findings.error(`rule 4: ${UNSAFE_ALLOWLIST}:${line}: ${dir} is not a workspace member; delete the entry`);
  }
  for (const member of members.values()) {
    const allowed = allow.get(member.dir);
    const sources = files.filter((f) => f.startsWith(`${member.dir}/`) && f.endsWith(".rs"));
    let unsafeCount = 0;
    for (const file of sources) {
      const code = stripRust(readRepoFile(file));
      unsafeCount += [...code.matchAll(/\bunsafe\b/g)].length;
      if (!allowed && /#!?\[\s*(?:allow|expect)\s*\([^)]*\bunsafe_code\b/.test(code)) {
        findings.error(`rule 4: ${file} allows unsafe_code, but ${member.dir} is not in ${UNSAFE_ALLOWLIST}`);
      }
    }
    for (const target of member.pkg.targets) {
      if (!target.kind.some((k) => ["lib", "bin", "proc-macro", "rlib", "cdylib", "staticlib"].includes(k))) continue;
      const file = repoPath(target.src_path);
      const code = stripRust(readRepoFile(file));
      if (allowed && !/#!\[\s*allow\s*\(\s*unsafe_code\s*\)\s*\]/.test(code)) {
        findings.error(`rule 4: ${file} is an allowlisted crate root: it needs #![allow(unsafe_code)] (the workspace denies it)`);
      }
      if (!allowed && !/#!\[\s*forbid\s*\(\s*unsafe_code\s*\)\s*\]/.test(code)) {
        findings.error(`rule 4: ${file} is a crate root without #![forbid(unsafe_code)] (only ${UNSAFE_ALLOWLIST} crates may use unsafe)`);
      }
    }
    if (allowed) {
      if (unsafeCount > allowed.ceiling) {
        findings.error(`rule 4: ${member.dir} has ${unsafeCount} \`unsafe\` sites, above its ceiling of ${allowed.ceiling} (${UNSAFE_ALLOWLIST}:${allowed.line}); move the new ones behind an existing safe function`);
      } else if (unsafeCount < allowed.ceiling) {
        findings.error(`rule 4: ${member.dir} has ${unsafeCount} \`unsafe\` sites, below its ceiling of ${allowed.ceiling}: lower ${UNSAFE_ALLOWLIST}:${allowed.line} to ${unsafeCount} (ceilings only go down)`);
      }
    }
  }
}

function checkAppRoot(): void {
  for (const member of members.values()) {
    if (member.tier !== "app") continue;
    const src = join(root, member.dir, "src");
    if (!existsSync(src)) continue;
    const count = readdirSync(src).filter((f) => f.endsWith(".rs")).length;
    const ceiling = APP_ROOT_FILES_CEILING.get(member.dir) ?? APP_ROOT_FILES_DEFAULT;
    if (count > ceiling) {
      findings.error(`rule 5: ${member.dir}/src has ${count} top-level .rs files, above ${ceiling}; put the new one in a folder (a module or a crate)`);
    } else if (count < ceiling && APP_ROOT_FILES_CEILING.has(member.dir)) {
      findings.error(`rule 5: ${member.dir}/src has ${count} top-level .rs files: lower its ceiling in scripts/arch-check.ts to ${Math.max(count, APP_ROOT_FILES_DEFAULT)}`);
    }
  }
  for (const file of files.filter((f) => /^(apps\/[^/]+|crates\/ghost-kernel)\/src\/.*\.rs$/.test(f))) {
    const code = stripRust(readRepoFile(file));
    const open = /\bpub\s+struct\s+Shell\s*\{/.exec(code);
    if (!open) continue;
    let depth = 1;
    let i = open.index + open[0].length;
    const start = i;
    for (; i < code.length && depth > 0; i += 1) {
      if (code[i] === "{") depth += 1;
      else if (code[i] === "}") depth -= 1;
    }
    // One field per line, as rustfmt and this repo write them.
    const fields = code.slice(start, i - 1).split("\n").filter((line) => /^\s*(?:pub(?:\([^)]*\))?\s+)?[a-z_][a-z0-9_]*\s*:[^:]/.test(line)).length;
    if (fields > SHELL_FIELD_CEILING) {
      findings.error(`rule 5: ${file}: Shell has ${fields} fields, above ${SHELL_FIELD_CEILING}; module state belongs in a slot`);
    }
  }
}

function checkWildcards(): void {
  for (const file of files.filter((f) => f.startsWith("apps/") && f.endsWith(".rs"))) {
    stripRust(readRepoFile(file)).split("\n").forEach((line, index) => {
      if (/\buse\s+crate\s*::\s*\*\s*;/.test(line)) findings.error(`rule 7: ${file}:${index + 1}: no \`use crate::*\`; import what the file uses`);
    });
  }
}

function checkModules(): void {
  const memberManifests = new Set([...members.values()].map((m) => `${m.dir}/Cargo.toml`));
  for (const manifest of files.filter((f) => /^(apps|modules|crates)\/.+\/Cargo\.toml$/.test(f))) {
    if (!memberManifests.has(manifest)) findings.error(`rule 9: ${manifest} is not a workspace member; add it to [workspace] members in Cargo.toml`);
  }
  const modules = [...members.values()].filter((m) => m.tier === "module");
  const lists = files.filter((f) => /^apps\/[^/]+\/src\/modules\.rs$/.test(f)).map((f) => stripRust(readRepoFile(f))).join("\n");
  for (const module of modules) {
    const id = module.dir.split("/")[1] ?? "";
    if (module.pkg.name !== `ghost-module-${id}`) {
      findings.error(`rule 9: ${module.dir}: the package must be named ghost-module-${id} (it is ${module.pkg.name})`);
    }
    const ident = module.pkg.name.replace(/-/g, "_");
    if (!new RegExp(`\\b${ident}\\b`).test(lists)) {
      findings.error(`rule 9: ${module.pkg.name} isn't listed in any app's src/modules.rs MODULES`);
    }
  }
}

function checkModuleClippy(): void {
  for (const module of [...members.values()].filter((m) => m.tier === "module")) {
    const transitional = exceptions.get(`transitional ${module.pkg.name}`);
    if (transitional) {
      transitional.used = true;
      continue;
    }
    const file = `${module.dir}/clippy.toml`;
    const config = files.includes(file) ? readRepoFile(file) : "";
    if (!/disallowed-methods[\s\S]*"std::thread::sleep"/.test(config)) {
      findings.error(`rule 11: ${file} must deny std::thread::sleep and blocking I/O in disallowed-methods (module code runs on the UI thread; see modules/twitch/clippy.toml)`);
    }
  }
}
