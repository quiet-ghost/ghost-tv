/**
 * A stand-in for GitHub in the publishing scripts' tests and the dev channel's rehearsal: a `gh`
 * on PATH that keeps releases, tags, pointers and CI runs in a folder, and logs every call.
 *
 * Drafts have no tag until published; a published release is immutable when the repository
 * setting is on (its assets can't change, its tag can't be deleted while it exists); digests are
 * computed from the bytes stored, unless a test overrides one. As for GITHUB_TOKEN, no release is
 * created or published on a commit whose workflows aren't master's. As GitHub's, its reads can lag
 * its writes (`lag`). With `GH_STUB=<folder>`.
 */
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const REPO = "quiet-ghost/ghost-tv";
export const BOT = "github-actions[bot]";
/** The tree of .github/workflows of master and of every commit, unless a test says otherwise. */
const WORKFLOWS = "1".repeat(40);

const STUB = String.raw`#!/usr/bin/env node
const fs = require("node:fs"), path = require("node:path"), crypto = require("node:crypto"), child = require("node:child_process");
const dir = process.env.GH_STUB, file = path.join(dir, "state.json");
const args = process.argv.slice(2);
fs.appendFileSync(path.join(dir, "calls.log"), args.join(" ") + "\n");
const s = JSON.parse(fs.readFileSync(file, "utf8"));
const save = () => fs.writeFileSync(file, JSON.stringify(s));
// What releases and tags were before this call, which reads that lag still show.
const { releases, tags, commits } = JSON.parse(JSON.stringify(s));
const wrote = () => {
  for (const kind of Object.keys(s.lag)) if (s.lag[kind] > 0) s.stale[kind] ??= { left: s.lag[kind], releases, tags, commits };
  save();
};
// What a read of this kind sees: the state, or while it lags the one before the first write it missed.
const seen = (kind) => {
  const stale = s.stale[kind];
  if (stale === undefined) return s;
  if (--stale.left === 0) delete s.stale[kind];
  save();
  return stale;
};
const die = (message) => { process.stderr.write("gh: " + message + "\n"); process.exit(1); };
const bytes = (r, name) => path.join(dir, "assets", String(r.id), name);
const hash = (from) => {
  const sum = crypto.createHash("sha256"), fd = fs.openSync(from, "r"), buffer = Buffer.alloc(1 << 20);
  for (let n; (n = fs.readSync(fd, buffer, 0, buffer.length, null)) > 0; ) sum.update(buffer.subarray(0, n));
  fs.closeSync(fd);
  return sum.digest("hex");
};
const view = (r) => ({ id: r.id, tag_name: r.tag_name, name: r.name, body: r.body, author: r.author, created_at: r.created_at, target_commitish: r.target_commitish,
  draft: r.draft, prerelease: r.prerelease, immutable: r.immutable,
  assets: r.assets.map((a) => ({ id: a.id, name: a.name, state: a.state, digest: a.digest ?? "sha256:" + (a.sha ?? hash(bytes(r, a.name))) })) });
const out = (v) => process.stdout.write(Object.entries(s.answers).find(([part]) => key.includes(part))?.[1] ?? JSON.stringify(v));
const locked = (r) => !r.draft && r.immutable;
const sha = (tag, from) => from.commits[tag] ?? "0".repeat(40);
const treeOf = (commit) => commit in s.commitWorkflows ? s.commitWorkflows[commit] : "${WORKFLOWS}";
const allowed = (commit) => { if (treeOf(commit) !== s.workflows) die("Not Found (HTTP 404)"); };
if (args[0] === "release" && args[1] === "download") {
  const r = s.releases.find((x) => x.tag_name === args[2] && !x.draft) ?? die("release not found");
  const to = args[args.indexOf("--dir") + 1];
  let found = 0;
  for (let i = 0; i < args.length; i++) if (args[i] === "--pattern" && r.assets.some((a) => a.name === args[i + 1])) { fs.copyFileSync(bytes(r, args[i + 1]), path.join(to, args[i + 1])); found++; }
  if (found === 0) die("no assets match the file pattern");
  process.exit(0);
}
if (args[0] !== "api") die("unexpected " + args.join(" "));
let method = "GET", input, endpoint; const fields = {};
for (let i = 1; i < args.length; i++) {
  const a = args[i];
  if (a === "-X" || a === "--method") method = args[++i];
  else if (a === "-H") i++;
  else if (a === "-f" || a === "-F") {
    const [k, ...v] = args[++i].split("=");
    let t = v.join("=");
    if (a === "-F" && t.startsWith("@")) t = fs.readFileSync(t.slice(1), "utf8");
    fields[k] = a === "-F" && (t === "true" || t === "false") ? t === "true" : t;
  }
  else if (a === "--input") input = args[++i];
  else if (a === "--paginate") {}
  else endpoint = a;
}
if (method === "GET" && Object.keys(fields).length > 0) method = "POST";
const key = method + " " + endpoint.replace("https://uploads.github.com/", "");
if (s.merge && key.includes(s.merge.before)) { s.workflows = s.merge.workflows; s.merge = null; save(); }
for (const [part, message] of Object.entries(s.failures)) if (key.includes(part)) die(message);
const R = "repos/${REPO}/";
const route = endpoint.replace("https://uploads.github.com/", "").replace(R, "");
const release = (id, from = s) => from.releases.find((r) => r.id === Number(id)) ?? die("Not Found (HTTP 404)");
const content = (text) => { if (text === null) die("Not Found (HTTP 404)"); out({ content: Buffer.from(text, "latin1").toString("base64") }); };
let m;
if (method === "GET" && route === "contents/latest?ref=tools-list") content(s.pointer);
else if (method === "GET" && route === "contents/latest?ref=dev-channel") {
  // From the bare repository the pointer is pushed to, when there is one.
  if (s.remote === null) content(s.devPointer);
  else {
    const shown = child.spawnSync("git", ["--git-dir", s.remote, "show", "refs/heads/dev-channel:latest"]);
    content(shown.status === 0 ? shown.stdout.toString("latin1") : null);
  }
} else if (method === "GET" && (m = /^contents\/\.github(?:\?ref=(.+))?$/.exec(route))) {
  const tree = m[1] === undefined ? s.workflows : treeOf(m[1]);
  tree === null ? die("Not Found (HTTP 404)") : out([{ name: "workflows", type: "dir", sha: tree }]);
} else if (method === "GET" && route.startsWith("actions/workflows/ci.yml/runs?")) {
  const query = new URLSearchParams(route.slice(route.indexOf("?") + 1));
  // Each call takes the next snapshot; the last one stays.
  const now = s.runs.length > 1 ? s.runs.shift() : (s.runs[0] ?? []);
  save();
  if (typeof now === "string") die(now);
  const found = now.filter((r) => r.head_sha === query.get("head_sha") && r.event === query.get("event") && r.head_branch === query.get("branch"));
  out({ total_count: found.length, workflow_runs: found });
} else if (method === "GET" && route === "releases?per_page=100") out(seen("listing").releases.map(view));
else if (method === "GET" && route === "releases/latest") { const r = s.releases.find((x) => x.tag_name === s.latest && !x.draft); r ? out(view(r)) : die("Not Found (HTTP 404)"); }
else if (method === "GET" && (m = /^releases\/tags\/(.+)$/.exec(route))) { const r = seen("tag").releases.find((x) => x.tag_name === m[1] && !x.draft); r ? out(view(r)) : die("Not Found (HTTP 404)"); }
else if (method === "GET" && (m = /^releases\/(\d+)$/.exec(route))) out(view(release(m[1], seen("id"))));
else if (method === "GET" && (m = /^git\/matching-refs\/tags\/(.*)$/.exec(route))) { const now = seen("tag"); out(now.tags.filter((t) => t.startsWith(m[1])).map((t) => ({ ref: "refs/tags/" + t, object: { type: "commit", sha: sha(t, now) } }))); }
else if (method === "GET" && (m = /^commits\/tags\/(.+)$/.exec(route))) { const now = seen("tag"); now.tags.includes(m[1]) ? out({ sha: sha(m[1], now) }) : die("No commit found for SHA (HTTP 422)"); }
else if (method === "GET" && route === "immutable-releases") { s.setting === "forbidden" ? die("Resource not accessible by integration (HTTP 403)") : out({ enabled: s.setting, enforced_by_owner: false }); }
else if (method === "POST" && route === "releases") {
  allowed(fields.target_commitish);
  const r = { id: s.next++, tag_name: fields.tag_name, name: fields.name, body: fields.body, author: { login: "${BOT}" }, created_at: new Date().toISOString().replace(/\.\d+/, ""),
    draft: fields.draft, prerelease: fields.prerelease, immutable: false, assets: [], target_commitish: fields.target_commitish, make_latest: fields.make_latest };
  s.releases.push(r); wrote(); out(view(r));
} else if (method === "PATCH" && (m = /^releases\/(\d+)$/.exec(route))) {
  const r = release(m[1]);
  if (fields.draft === false && r.draft) allowed(fields.target_commitish ?? r.target_commitish);
  for (const k of ["name", "body", "target_commitish", "prerelease"]) if (fields[k] !== undefined) r[k] = fields[k];
  if (fields.draft === false && r.draft) {
    r.draft = false; r.immutable = s.setting === true;
    if (!s.tags.includes(r.tag_name)) { s.tags.push(r.tag_name); s.commits[r.tag_name] = r.target_commitish; }
    if (s.becomesLatest) s.latest = r.tag_name;
  }
  wrote(); out(view(r));
} else if (method === "POST" && (m = /^releases\/(\d+)\/assets\?name=(.+)$/.exec(route))) {
  const r = release(m[1]);
  if (locked(r)) die("Cannot upload assets to an immutable release (HTTP 422)");
  if (r.assets.some((a) => a.name === m[2])) die("already_exists (HTTP 422)");
  const to = bytes(r, m[2]);
  fs.mkdirSync(path.dirname(to), { recursive: true });
  fs.rmSync(to, { force: true });
  if (s.corruptUpload) fs.writeFileSync(to, "not what was sent");
  // Large files are linked, not copied, when the caller's are on the same disk and stay put.
  else if (s.link && fs.statSync(input).size > 1 << 20) fs.linkSync(input, to);
  else fs.copyFileSync(input, to);
  r.assets.push({ id: s.next++, name: m[2], state: "uploaded", sha: hash(to) }); wrote(); out({});
} else if (method === "DELETE" && (m = /^releases\/assets\/(\d+)$/.exec(route))) {
  const r = s.releases.find((x) => x.assets.some((a) => a.id === Number(m[1]))) ?? die("Not Found (HTTP 404)");
  if (locked(r)) die("Cannot delete assets of an immutable release (HTTP 422)");
  r.assets = r.assets.filter((a) => a.id !== Number(m[1])); wrote();
} else if (method === "DELETE" && (m = /^releases\/(\d+)$/.exec(route))) {
  release(m[1]); s.releases = s.releases.filter((r) => r.id !== Number(m[1])); wrote();
} else if (method === "DELETE" && (m = /^git\/refs\/tags\/(.+)$/.exec(route))) {
  if (!s.tags.includes(m[1])) die("Reference does not exist (HTTP 422)");
  if (s.releases.some((r) => r.tag_name === m[1] && locked(r))) die("Cannot delete the tag of an immutable release (HTTP 422)");
  s.tags = s.tags.filter((t) => t !== m[1]); delete s.commits[m[1]]; wrote();
} else die("stub gh: unexpected " + key);
`;

export interface Asset {
  readonly name: string;
  readonly body: string;
  readonly state?: string;
  readonly digest?: string;
}

export interface Release {
  readonly tag: string;
  readonly draft?: boolean;
  readonly prerelease?: boolean;
  readonly immutable?: boolean;
  readonly assets?: readonly Asset[];
  /** Who made it; the publishing workflow's token by default. */
  readonly author?: string;
  readonly notes?: string;
  /** The commit its tag is on. */
  readonly commit?: string;
  readonly createdAt?: string;
}

export interface WorkflowRun {
  readonly head_sha: string;
  readonly head_branch: string;
  readonly event: string;
  readonly status: string;
  readonly conclusion: string | null;
  readonly html_url: string;
  readonly created_at: string;
  readonly run_number: number;
}

export interface Options {
  /** The tools list's pointer. */
  readonly pointer?: string | null;
  /** The dev channel's pointer, when there is no `remote`. */
  readonly devPointer?: string | null;
  /** A bare git repository whose dev-channel branch is the dev channel's pointer. */
  readonly remote?: string;
  readonly releases?: readonly Release[];
  readonly tags?: readonly string[];
  readonly latest?: string | null;
  readonly setting?: boolean | "forbidden";
  /** A call whose "METHOD path" contains a key fails with that message. */
  readonly failures?: Record<string, string>;
  readonly corruptUpload?: boolean;
  readonly becomesLatest?: boolean;
  /** CI's runs as each successive call sees them; a string is that call failing with it. */
  readonly runs?: ReadonlyArray<readonly WorkflowRun[] | string>;
  readonly link?: boolean;
  /** The tree of master's .github/workflows; null when it has none. */
  readonly workflows?: string | null;
  /** Commits whose workflows differ from `WORKFLOWS`. */
  readonly commitWorkflows?: Record<string, string | null>;
  /** How many reads of each kind still show what was there before a write: the list of releases, a
   * release or commit by its tag, a release by its id. */
  readonly lag?: { readonly listing?: number; readonly tag?: number; readonly id?: number };
  /** The answer to a call whose "METHOD path" contains a key is this text instead; what the call does stays. */
  readonly answers?: Record<string, string>;
  /** A merge landing just before the first call whose "METHOD path" contains `before`. */
  readonly merge?: { readonly before: string; readonly workflows: string | null };
}

export interface StubRelease {
  readonly id: number;
  readonly tag_name: string;
  readonly name?: string;
  readonly body?: string;
  readonly target_commitish?: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly immutable: boolean;
  readonly assets: ReadonlyArray<{ readonly id: number; readonly name: string; readonly state: string }>;
  readonly make_latest?: string;
}

export interface StubState {
  readonly pointer: string | null;
  readonly releases: readonly StubRelease[];
  readonly tags: readonly string[];
  readonly latest: string | null;
}

export interface World {
  readonly dir: string;
  readonly state: () => StubState;
  readonly calls: () => string[];
}

/** Writes the stand-in `gh` into <dir>, to be put first on PATH. */
export function stubBin(dir: string): string {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "gh"), STUB);
  chmodSync(join(dir, "gh"), 0o755);
  return dir;
}

/** An asset as the stub keeps it; `digest` overrides the one computed from its bytes. */
interface SeedAsset {
  readonly id: number;
  readonly name: string;
  readonly state: string;
  digest?: string;
}

/** A fresh stub GitHub in <dir>, which GH_STUB then names. */
export function github(dir: string, options: Options = {}): World {
  mkdirSync(dir, { recursive: true });
  let next = 1;
  const commits: Record<string, string> = {};
  const releases = (options.releases ?? []).map((r) => {
    const id = next++;
    const assets = (r.assets ?? []).map((a) => {
      mkdirSync(join(dir, "assets", String(id)), { recursive: true });
      writeFileSync(join(dir, "assets", String(id), a.name), a.body);
      const asset: SeedAsset = { id: next++, name: a.name, state: a.state ?? "uploaded" };
      if (a.digest !== undefined) asset.digest = a.digest;
      return asset;
    });
    if (r.commit !== undefined) commits[r.tag] = r.commit;
    return {
      id,
      tag_name: r.tag,
      name: r.tag,
      body: r.notes ?? "",
      author: { login: r.author ?? BOT },
      created_at: r.createdAt ?? "2026-01-01T00:00:00Z",
      target_commitish: r.commit ?? "master",
      draft: r.draft ?? false,
      prerelease: r.prerelease ?? true,
      immutable: r.immutable ?? false,
      assets,
    };
  });
  const tags = options.tags ?? releases.filter((r) => !r.draft).map((r) => r.tag_name);
  writeFileSync(
    join(dir, "state.json"),
    JSON.stringify({
      pointer: options.pointer ?? null,
      devPointer: options.devPointer ?? null,
      remote: options.remote ?? null,
      releases,
      tags,
      commits,
      latest: options.latest ?? null,
      setting: options.setting ?? false,
      failures: options.failures ?? {},
      corruptUpload: options.corruptUpload ?? false,
      becomesLatest: options.becomesLatest ?? false,
      runs: options.runs ?? [],
      link: options.link ?? false,
      workflows: options.workflows === undefined ? WORKFLOWS : options.workflows,
      commitWorkflows: options.commitWorkflows ?? {},
      merge: options.merge ?? null,
      lag: options.lag ?? {},
      stale: {},
      answers: options.answers ?? {},
      next,
    }),
  );
  writeFileSync(join(dir, "calls.log"), "");
  return {
    dir,
    state: () => JSON.parse(readFileSync(join(dir, "state.json"), "utf8")),
    calls: () => readFileSync(join(dir, "calls.log"), "utf8").split("\n").filter((l) => l !== ""),
  };
}

/** Changes a running stub, as time passing on GitHub would. */
export function patch(world: World, edit: Pick<Options, "corruptUpload" | "failures" | "devPointer" | "workflows" | "lag" | "answers">): void {
  const file = join(world.dir, "state.json");
  // Without lag, reads catch up at once.
  const caughtUp = edit.lag === undefined ? {} : { stale: {} };
  writeFileSync(file, JSON.stringify({ ...JSON.parse(readFileSync(file, "utf8")), ...edit, ...caughtUp }));
}

/** Where the stub keeps an asset's bytes. */
export const assetPath = (world: World, release: StubRelease, name: string): string => join(world.dir, "assets", String(release.id), name);
