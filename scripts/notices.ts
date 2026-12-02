/**
 * Generates THIRD_PARTY_NOTICES.md from licenses/notices.md (the hand-written sections) and the
 * lockfiles: the Rust crates the app links (cargo-about over Cargo.lock, licenses/about.toml), the
 * YouTube worker's runtime packages (package-lock.json) and the Bun sidecars' runtime packages
 * (sidecars/bun.lock). Licence texts are read from the installed packages, so run it after
 * `npm ci` and `bun install` (in sidecars/), on Linux x64: packages for other platforms aren't
 * installed there, and are listed by name and licence only.
 *
 * Needs cargo-about 0.9.3 (`cargo install cargo-about --locked --features cli --version 0.9.3`):
 * another version may word the texts differently.
 *
 * The file isn't kept in the repo: the release workflow generates it and ships it with each
 * download. CI runs it on dependency changes, so a dependency under a licence that isn't on the
 * accepted list fails the pull request (.github/workflows/notices.yml).
 *
 * Usage: node scripts/notices.ts [--out <file>]   (or scripts/notices; default
 * target/THIRD_PARTY_NOTICES.md)
 */
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { Schema } from "effect";
import { cargoMetadata, readRepoFile, root } from "./lib/repo.ts";
import { WORKER_NOT_SHIPPED } from "./lib/worker.ts";

const OUT_FLAG = process.argv.indexOf("--out");
const OUTPUT = OUT_FLAG === -1 ? join(root, "target", "THIRD_PARTY_NOTICES.md") : (process.argv[OUT_FLAG + 1] ?? "");
const TEMPLATE = "licenses/notices.md";
const CARGO_ABOUT_VERSION = "0.9.3";
/** The platforms releases ship for: optional packages for others aren't shipped. */
const SHIPPED_OS = new Set(["linux", "win32"]);
const SHIPPED_CPU = new Set(["x64"]);
const LICENCE_FILE = /^(licen[cs]e|copying|notice)(\.|-|$)/i;
/** Type declarations only: nothing of them is in a build. */
const typesOnly = (name: string): boolean => name.startsWith("@types/");

function fail(message: string): never {
  console.error(`notices: ${message}`);
  process.exit(1);
}

/** Line endings, trailing spaces and surrounding blank lines evened out, so output is stable. */
const tidy = (text: string): string =>
  text
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => line.trimEnd())
    .join("\n")
    .replace(/^\n+|\n+$/g, "");

const fence = (text: string): string => ["````text", tidy(text), "````"].join("\n");

const decodeJson = <A, I>(schema: Schema.Codec<A, I>, text: string, source: string): A => {
  try {
    return Schema.decodeUnknownSync(schema)(JSON.parse(text));
  } catch (error) {
    return fail(`${source} isn't in the expected format (${String(error)}). The notices were not written.`);
  }
};

// ── Rust: cargo-about ──────────────────────────────────────────────────────────────────────

const AboutCrate = Schema.Struct({
  name: Schema.String,
  version: Schema.String,
  source: Schema.NullOr(Schema.String),
  repository: Schema.optional(Schema.NullOr(Schema.String)),
});
const About = Schema.Struct({
  licenses: Schema.Array(
    Schema.Struct({
      name: Schema.String,
      id: Schema.String,
      text: Schema.String,
      used_by: Schema.Array(Schema.Struct({ crate: AboutCrate })),
    }),
  ),
});

function cargoAboutVersion(): string {
  const run = spawnSync("cargo", ["about", "--version"], { cwd: root, encoding: "utf8" });
  return run.status === 0 ? run.stdout.trim().replace(/^cargo-about\s+/, "") : "";
}

function rustSection(): string {
  const version = cargoAboutVersion();
  if (version === "") {
    fail(`cargo-about isn't installed. Install it with \`cargo install cargo-about --locked --features cli --version ${CARGO_ABOUT_VERSION}\`, then rerun.`);
  }
  if (version !== CARGO_ABOUT_VERSION) {
    fail(`cargo-about ${version} is installed; the notices are generated with ${CARGO_ABOUT_VERSION} so every machine writes the same file. Install it with \`cargo install cargo-about --locked --features cli --version ${CARGO_ABOUT_VERSION}\`.`);
  }
  // Fetch first, then read only local files: the texts come from the crates as published.
  execFileSync("cargo", ["fetch", "--locked"], { cwd: root, stdio: ["ignore", "ignore", "inherit"] });
  const args = ["about", "generate", "--frozen", "--fail", "--format", "json", "-m", "apps/desktop/Cargo.toml", "-c", "licenses/about.toml"];
  const run = spawnSync("cargo", args, { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  if (run.status !== 0) {
    fail(`\`cargo ${args.join(" ")}\` failed (a crate's licence may not be in licenses/about.toml's \`accepted\` list):\n${run.stderr}`);
  }
  const about = decodeJson(About, run.stdout, "cargo-about's JSON");

  const counts = new Map<string, { name: string; crates: number }>();
  const blocks: string[] = [];
  const groups = about.licenses
    .map((licence) => ({
      ...licence,
      // ghost-tv's own crates (path dependencies) are MIT under LICENSE, not third-party.
      crates: [...new Map(licence.used_by.filter((use) => use.crate.source !== null).map((use) => [`${use.crate.name} ${use.crate.version}`, use.crate])).values()]
        .toSorted((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version)),
    }))
    .filter((licence) => licence.crates.length > 0)
    .toSorted((a, b) => a.id.localeCompare(b.id) || (a.crates[0]?.name ?? "").localeCompare(b.crates[0]?.name ?? ""));
  for (const licence of groups) {
    const count = counts.get(licence.id) ?? { name: licence.name, crates: 0 };
    counts.set(licence.id, { name: count.name, crates: count.crates + licence.crates.length });
    const users = licence.crates.map((crate) => `[\`${crate.name} ${crate.version}\`](${crate.repository ?? `https://crates.io/crates/${crate.name}`})`);
    blocks.push([`### ${licence.name} (\`${licence.id}\`)`, "", `Used by: ${users.join(", ")}`, "", fence(licence.text)].join("\n"));
  }
  const overview = [...counts.entries()]
    .toSorted((a, b) => b[1].crates - a[1].crates || a[0].localeCompare(b[0]))
    .map(([id, { name, crates }]) => `| ${name} | \`${id}\` | ${crates} |`);
  return ["| Licence | SPDX | Crates |", "| --- | --- | --- |", ...overview, "", ...blocks.flatMap((block) => [block, ""])].join("\n").trimEnd();
}

// ── JavaScript: packages from a lockfile ───────────────────────────────────────────────────

interface JsPackage {
  readonly name: string;
  readonly version: string;
  readonly licence: string;
  /** The installed package's folder, or null when it isn't installed (another platform's). */
  readonly dir: string | null;
}

const ships = (os: readonly string[], cpu: readonly string[], libc: readonly string[]): boolean =>
  (os.length === 0 || os.some((name) => SHIPPED_OS.has(name))) &&
  (cpu.length === 0 || cpu.some((name) => SHIPPED_CPU.has(name))) &&
  (libc.length === 0 || libc.includes("glibc"));

/** Runtime dependencies to follow: optional peers are used only if something else installs them. */
const runtimeDeps = (
  deps: Readonly<Record<string, string>> | undefined,
  peers: Readonly<Record<string, string>> | undefined,
  optionalPeers: readonly string[],
): string[] => [...Object.keys(deps ?? {}), ...Object.keys(peers ?? {}).filter((peer) => !optionalPeers.includes(peer))].filter((name) => !typesOnly(name));

const asList = (value: string | readonly string[] | undefined): readonly string[] =>
  value === undefined ? [] : Array.isArray(value) ? value : [String(value)];

const Licence = Schema.Union([Schema.String, Schema.Struct({ type: Schema.String })]);
const licenceId = (licence: typeof Licence.Type | undefined): string =>
  licence === undefined ? "UNKNOWN" : Schema.is(Schema.String)(licence) ? licence : licence.type;

function licenceTexts(dir: string | null): string {
  if (dir === null) return "_Not installed on Linux x64, where these notices are generated (a package for another platform); see the package for its licence text._";
  const files = readdirSync(dir).filter((file) => LICENCE_FILE.test(file)).toSorted();
  if (files.length === 0) return "_The package ships no licence file; its licence is the one named above._";
  return files.map((file) => fence(readFileSync(join(dir, file), "utf8"))).join("\n\n");
}

/** Packages grouped by identical licence texts, so a text shared by many appears once. */
function jsSection(packages: readonly JsPackage[]): string {
  const sorted = [...new Map(packages.map((pkg) => [`${pkg.name}@${pkg.version}`, pkg])).values()]
    .toSorted((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
  const table = sorted.map((pkg) => `| \`${pkg.name}\` | ${pkg.version} | \`${pkg.licence}\` |`);
  const groups = new Map<string, JsPackage[]>();
  for (const pkg of sorted) {
    const key = `${pkg.licence}\n${licenceTexts(pkg.dir)}`;
    groups.set(key, [...(groups.get(key) ?? []), pkg]);
  }
  const blocks = [...groups.entries()].map(([key, members]) => {
    const [licence = "", ...text] = key.split("\n");
    const names = members.map((pkg) => `\`${pkg.name}@${pkg.version}\``).join(", ");
    return [`### ${names} (\`${licence}\`)`, "", text.join("\n")].join("\n");
  });
  return ["| Package | Version | Licence |", "| --- | --- | --- |", ...table, "", ...blocks.flatMap((block) => [block, ""])].join("\n").trimEnd();
}

const Deps = Schema.optional(Schema.Record(Schema.String, Schema.String));

// npm's package-lock.json (v3): every installed package by its folder.
const NpmEntry = Schema.Struct({
  name: Schema.optional(Schema.String),
  version: Schema.optional(Schema.String),
  license: Schema.optional(Licence),
  link: Schema.optional(Schema.Boolean),
  os: Schema.optional(Schema.Array(Schema.String)),
  cpu: Schema.optional(Schema.Array(Schema.String)),
  libc: Schema.optional(Schema.Array(Schema.String)),
  dependencies: Deps,
  optionalDependencies: Deps,
  peerDependencies: Deps,
  peerDependenciesMeta: Schema.optional(Schema.Record(Schema.String, Schema.Struct({ optional: Schema.optional(Schema.Boolean) }))),
});
const NpmLock = Schema.Struct({ packages: Schema.Record(Schema.String, NpmEntry) });

/** The worker's runtime packages: its dependencies and theirs, resolved as Node does. */
function workerPackages(): JsPackage[] {
  const lock = decodeJson(NpmLock, readRepoFile("package-lock.json"), "package-lock.json");
  const entries = new Map(Object.entries(lock.packages));
  const resolve = (from: string, dep: string): string | null => {
    let base = from;
    for (;;) {
      const candidate = `${base === "" ? "" : `${base}/`}node_modules/${dep}`;
      if (entries.has(candidate)) return candidate;
      if (base === "") return null;
      const parent = base.lastIndexOf("/node_modules/");
      base = parent === -1 ? "" : base.slice(0, parent);
    }
  };
  const found: JsPackage[] = [];
  const seen = new Set<string>();
  const visit = (location: string): void => {
    const entry = entries.get(location);
    if (entry === undefined || seen.has(location)) return;
    seen.add(location);
    if (location.includes("node_modules/")) {
      const name = entry.name ?? location.slice(location.lastIndexOf("node_modules/") + "node_modules/".length);
      if (!ships(entry.os ?? [], entry.cpu ?? [], entry.libc ?? []) || WORKER_NOT_SHIPPED.has(name)) return;
      const dir = join(root, location);
      found.push({
        name,
        version: entry.version ?? "",
        licence: licenceId(entry.license),
        dir: existsSync(dir) ? dir : null,
      });
    }
    const optionalPeers = Object.entries(entry.peerDependenciesMeta ?? {}).filter(([, meta]) => meta.optional === true).map(([peer]) => peer);
    for (const dep of runtimeDeps({ ...entry.dependencies, ...entry.optionalDependencies }, entry.peerDependencies, optionalPeers)) {
      const target = resolve(location, dep);
      if (target !== null) visit(target);
    }
  };
  if (!entries.has("sidecars/youtube-worker")) fail("package-lock.json has no sidecars/youtube-worker workspace.");
  visit("sidecars/youtube-worker");
  return found;
}

// Bun's sidecars/bun.lock: JSON with trailing commas; packages keyed by their path of names.
const BunMeta = Schema.Struct({
  dependencies: Deps,
  optionalDependencies: Deps,
  peerDependencies: Deps,
  optionalPeers: Schema.optional(Schema.Array(Schema.String)),
  os: Schema.optional(Schema.Union([Schema.String, Schema.Array(Schema.String)])),
  cpu: Schema.optional(Schema.Union([Schema.String, Schema.Array(Schema.String)])),
});
const BunEntry = Schema.Array(Schema.Union([Schema.String, BunMeta]));
const BunLock = Schema.Struct({
  workspaces: Schema.Record(Schema.String, Schema.Struct({ name: Schema.String, dependencies: Deps })),
  packages: Schema.Record(Schema.String, BunEntry),
});
const BunPackageJson = Schema.Struct({ license: Schema.optional(Licence) });

/** The folder `bun install`'s isolated layout puts a package in, if installed. */
function bunPackageDir(name: string, version: string): string | null {
  const store = join(root, "sidecars", "node_modules", ".bun");
  if (!existsSync(store)) return null;
  const prefix = `${name.replace("/", "+")}@${version}`;
  const folder = readdirSync(store).filter((entry) => entry === prefix || entry.startsWith(`${prefix}+`)).toSorted()[0];
  if (folder === undefined) return null;
  const dir = join(store, folder, "node_modules", name);
  return existsSync(dir) ? dir : null;
}

/** A bun.lock key's package names: `a/@s/b/c` is ["a", "@s/b", "c"]. */
const keyNames = (key: string): string[] =>
  key.split("/").reduce<string[]>((acc, part) => {
    const last = acc.at(-1);
    return last !== undefined && last.startsWith("@") && !last.includes("/") ? [...acc.slice(0, -1), `${last}/${part}`] : [...acc, part];
  }, []);

/** The runtime packages of the service, the overlay and the shared packages. */
function sidecarPackages(): JsPackage[] {
  const text = readRepoFile("sidecars/bun.lock").replace(/,(\s*[}\]])/g, "$1");
  const lock = decodeJson(BunLock, text, "sidecars/bun.lock");
  const packages = new Map(Object.entries(lock.packages));
  const workspaces = new Map(Object.entries(lock.workspaces).filter(([path]) => path !== ""));
  const resolve = (from: string, dep: string): string | null => {
    const chain = keyNames(from);
    for (let depth = chain.length; depth >= 0; depth -= 1) {
      const candidate = [...chain.slice(0, depth), dep].join("/");
      if (packages.has(candidate)) return candidate;
    }
    return null;
  };
  const found: JsPackage[] = [];
  const seen = new Set<string>();
  const visit = (key: string): void => {
    const entry = packages.get(key);
    if (entry === undefined || seen.has(key)) return;
    seen.add(key);
    const spec = entry.find(Schema.is(Schema.String)) ?? "";
    const meta = entry.find(Schema.is(BunMeta));
    const at = spec.lastIndexOf("@");
    const name = spec.slice(0, at);
    const version = spec.slice(at + 1);
    const workspace = version.startsWith("workspace:") ? workspaces.get(version.slice("workspace:".length)) : undefined;
    const deps = workspace !== undefined
      ? runtimeDeps(workspace.dependencies, undefined, [])
      : runtimeDeps({ ...meta?.dependencies, ...meta?.optionalDependencies }, meta?.peerDependencies, meta?.optionalPeers ?? []);
    if (workspace === undefined) {
      if (!ships(asList(meta?.os), asList(meta?.cpu), [])) return;
      const dir = bunPackageDir(name, version);
      const manifest = dir === null ? undefined : decodeJson(BunPackageJson, readFileSync(join(dir, "package.json"), "utf8"), `${name}'s package.json`);
      found.push({ name, version, licence: licenceId(manifest?.license), dir });
    }
    for (const dep of deps) {
      const target = resolve(key, dep);
      if (target !== null) visit(target);
    }
  };
  for (const workspace of workspaces.values()) {
    for (const dep of runtimeDeps(workspace.dependencies, undefined, [])) {
      const target = resolve(workspace.name, dep);
      if (target !== null) visit(target);
    }
  }
  return found;
}

// ── Assembly ───────────────────────────────────────────────────────────────────────────────

/** Rune's checkout (the `rune` crate's manifest is crates/rune/Cargo.toml in it). */
function runeCrateDir(): string {
  const rune = cargoMetadata().packages.find((pkg) => pkg.name === "rune");
  if (rune === undefined) return fail("`cargo metadata` lists no `rune` package; the Rune sections can't be filled.");
  return dirname(rune.manifest_path);
}

const runeDir = runeCrateDir();
const parts = new Map<string, string>([
  ["opencode-rune-licence", tidy(readRepoFile("crates/ghost-kernel/LICENSE.opencode-rune"))],
  ["rune-licence", tidy(readFileSync(join(runeDir, "..", "..", "LICENSE"), "utf8"))],
  ["inter-licence", tidy(readFileSync(join(runeDir, "assets", "Inter-LICENSE.txt"), "utf8"))],
  ["rust", rustSection()],
  ["worker", jsSection(workerPackages())],
  ["sidecars", jsSection(sidecarPackages())],
]);
const output = `${readRepoFile(TEMPLATE).replace(/\{\{([a-z-]+)\}\}/g, (_match, key: string) => parts.get(key) ?? fail(`${TEMPLATE} names {{${key}}}, which the script doesn't fill.`)).trimEnd()}\n`;

if (OUTPUT === "") fail("--out needs a file path.");
mkdirSync(dirname(OUTPUT), { recursive: true });
writeFileSync(OUTPUT, output);
console.log(`notices: wrote ${OUTPUT}`);
