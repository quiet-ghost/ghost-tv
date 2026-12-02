/**
 * Copies the worker as the AppImage ships it: the bundle (dist/) and, beside it, the packages it
 * imports at run time as package-lock.json installed them, without WORKER_NOT_SHIPPED.
 *
 * Usage, after `npm ci` and `npm run build`: node scripts/appimage/worker-files.ts <out-dir>
 */
import { cpSync, existsSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { isBuiltin } from "node:module";
import { join, relative, sep } from "node:path";
import { Schema } from "effect";
import { readRepoFile, root } from "../lib/repo.ts";
import { WORKER_NOT_SHIPPED } from "../lib/worker.ts";

const WORKSPACE = "sidecars/youtube-worker";

function fail(message: string): never {
  console.error(`worker-files: ${message}`);
  process.exit(1);
}

const out = process.argv[2] ?? fail("usage: node scripts/appimage/worker-files.ts <out-dir>");
const dist = join(root, WORKSPACE, "dist");
if (!existsSync(join(dist, "main.js"))) fail(`${WORKSPACE}/dist/main.js is missing. Run \`npm ci && npm run build\` first.`);

const Deps = Schema.optional(Schema.Record(Schema.String, Schema.String));
const NpmLock = Schema.Struct({
  packages: Schema.Record(
    Schema.String,
    Schema.Struct({
      name: Schema.optional(Schema.String),
      dependencies: Deps,
      optionalDependencies: Deps,
      peerDependencies: Deps,
      peerDependenciesMeta: Schema.optional(Schema.Record(Schema.String, Schema.Struct({ optional: Schema.optional(Schema.Boolean) }))),
    }),
  ),
});
const lock = (() => {
  try {
    return Schema.decodeUnknownSync(NpmLock)(JSON.parse(readRepoFile("package-lock.json")));
  } catch (error) {
    return fail(`package-lock.json isn't in the expected format (${String(error)}). Nothing was copied.`);
  }
})();
const entries = new Map(Object.entries(lock.packages));

/** A package's folder in the lockfile, found from `from` the way Node looks it up. */
function resolve(from: string, dep: string): string | null {
  let base = from;
  for (;;) {
    const candidate = `${base === "" ? "" : `${base}/`}node_modules/${dep}`;
    if (entries.has(candidate)) return candidate;
    if (base === "") return null;
    const parent = base.lastIndexOf("/node_modules/");
    base = parent === -1 ? "" : base.slice(0, parent);
  }
}

/** The package a bare import names: `@scope/name` or `name`, without a subpath. */
const packageOf = (specifier: string): string => specifier.split("/").slice(0, specifier.startsWith("@") ? 2 : 1).join("/");

// esbuild leaves only its external packages as imports: line-start statements and dynamic imports.
const IMPORTS = [/^(?:import|export)\b[^;"']*?["']([^"']+)["']/gm, /\bimport\(\s*["']([^"']+)["']\s*\)/g];
const imported = new Set<string>();
for (const file of readdirSync(dist).filter((name) => name.endsWith(".js"))) {
  const code = readFileSync(join(dist, file), "utf8");
  for (const match of IMPORTS.flatMap((pattern) => [...code.matchAll(pattern)])) {
    const specifier = match[1] ?? "";
    if (!specifier.startsWith(".") && !isBuiltin(specifier)) imported.add(packageOf(specifier));
  }
}

const locations = new Set<string>();
const visit = (location: string): void => {
  const entry = entries.get(location);
  const name = location.slice(location.lastIndexOf("node_modules/") + "node_modules/".length);
  if (entry === undefined || locations.has(location) || WORKER_NOT_SHIPPED.has(name)) return;
  // Optional packages for other platforms aren't installed, and aren't needed here.
  if (!existsSync(join(root, location))) return;
  locations.add(location);
  const optionalPeers = new Set(Object.entries(entry.peerDependenciesMeta ?? {}).filter(([, meta]) => meta.optional === true).map(([peer]) => peer));
  const peers = Object.keys(entry.peerDependencies ?? {}).filter((peer) => !optionalPeers.has(peer));
  for (const dep of [...Object.keys({ ...entry.dependencies, ...entry.optionalDependencies }), ...peers]) {
    const target = resolve(location, dep);
    if (target !== null) visit(target);
  }
};
for (const name of imported) {
  const location = resolve(WORKSPACE, name);
  if (location === null) fail(`the worker bundle imports \`${name}\`, which package-lock.json doesn't install for ${WORKSPACE}.`);
  visit(location);
}

rmSync(out, { recursive: true, force: true });
cpSync(dist, join(out, "dist"), { recursive: true });
for (const location of locations) {
  const source = join(root, location);
  const target = join(out, location.startsWith(`${WORKSPACE}/`) ? location.slice(WORKSPACE.length + 1) : location);
  // Nested node_modules are packages of their own: copied when the walk reaches them.
  cpSync(source, target, { recursive: true, filter: (path) => !relative(source, path).split(sep).includes("node_modules") });
}

// Nothing of WORKER_NOT_SHIPPED may ship, at any depth.
const shipped = (dir: string): string[] =>
  !existsSync(dir)
    ? []
    : readdirSync(dir).flatMap((name) => {
        const names = name.startsWith("@") ? readdirSync(join(dir, name)).map((sub) => `${name}/${sub}`) : [name];
        return names.flatMap((pkg) => [pkg, ...shipped(join(dir, pkg, "node_modules"))]);
      });
const leaked = shipped(join(out, "node_modules")).filter((name) => WORKER_NOT_SHIPPED.has(name));
if (leaked.length > 0) fail(`${leaked.join(", ")} ended up in the worker's files; they must not ship (scripts/lib/worker.ts).`);
console.log(`worker-files: dist/ and ${locations.size} packages (for ${[...imported].join(", ") || "no imports"}) in ${out}`);
