/**
 * The libmpv/FFmpeg runtime a master job already built, for a dev build: its four files in --out,
 * or none, and the caller builds from source. Prints `artifact=`, `why=` and `reused=`, also
 * appended to $GITHUB_OUTPUT when set.
 *
 * Why it's sound: where the bytes come from isn't trusted (any run can upload an artifact of any
 * name). What's trusted is GitHub's signed statement that dev.yml on master signed exactly these
 * bytes at one commit in one run on a GitHub-hosted runner. Only its `attest` job can sign, and it
 * signs what that run's runtime jobs (dev-runtime.yml) built. That commit is an ancestor of the one
 * being built, and everything that decides what the runtime is, and what gets signed, reads the
 * same in git at both.
 *
 * Usage: GH_REPO=<owner/name> GITHUB_REPOSITORY_ID=<id> node scripts/dev-channel/runtime-reuse.ts
 *        --platform <linux|windows> --commit <sha> --out <dir>
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, closeSync, lstatSync, mkdirSync, mkdtempSync, openSync, readFileSync, readSync, readdirSync, renameSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { ghApi } from "./gh.ts";

// Everything that decides what the runtime is, who signs what, or whether an earlier one is taken.
const INPUTS = [
  "scripts/runtime",
  "docs/runtime-builds.md",
  ".github/workflows/runtime.yml",
  ".github/workflows/dev.yml",
  ".github/workflows/dev-runtime.yml",
  "scripts/dev-channel/runtime-reuse.ts",
  "scripts/dev-channel/gh.ts",
  "scripts/release/sums.sh",
];
const PREDICATE = "https://slsa.dev/provenance/v1";
const MAX_ARTIFACT_BYTES = 300 * 1024 * 1024;
const MAX_TRIED = 3;
// A runtime is rebuilt at least this often, so the build's unpinned packages don't go stale and a
// vanished source mirror shows before a stable release needs it.
const MAX_AGE_MS = 14 * 24 * 60 * 60 * 1000;
const CLOCK_SKEW_MS = 60 * 60 * 1000;

type Checked<T> = { readonly ok: true; readonly value: T } | { readonly ok: false; readonly error: string };
const good = <T>(value: T): Checked<T> => ({ ok: true, value });
const bad = (error: string): Checked<never> => ({ ok: false, error });

/** GitHub's listing of an artifact: only used to choose what to download. */
interface Artifact {
  readonly name?: string;
  readonly expired?: boolean;
  readonly size_in_bytes?: number;
  readonly created_at?: string;
  readonly workflow_run?: { readonly id?: number; readonly repository_id?: number; readonly head_repository_id?: number; readonly head_branch?: string } | null;
}

/** The fields of a signing certificate that are checked, as `gh attestation verify` names them. */
interface Certificate {
  readonly subjectAlternativeName?: string;
  readonly buildSignerURI?: string;
  readonly buildSignerDigest?: string;
  readonly buildConfigURI?: string;
  readonly buildConfigDigest?: string;
  readonly buildTrigger?: string;
  readonly issuer?: string;
  readonly runnerEnvironment?: string;
  readonly runInvocationURI?: string;
  readonly sourceRepositoryURI?: string;
  readonly sourceRepositoryIdentifier?: string;
  readonly sourceRepositoryRef?: string;
  readonly sourceRepositoryDigest?: string;
}

/** One element of `gh attestation verify --format json`. */
interface Verified {
  readonly verificationResult?: {
    readonly signature?: { readonly certificate?: Certificate };
    readonly verifiedTimestamps?: readonly ({ readonly timestamp?: string } | null)[];
    readonly statement?: {
      readonly predicateType?: string;
      readonly subject?: readonly ({ readonly name?: string; readonly digest?: { readonly sha256?: string } } | null)[];
    };
  };
}

/** Where an attestation says a file was made: the commit and the run. */
interface Origin {
  readonly commit: string;
  readonly run: string;
}

function fail(message: string): never {
  console.error(`::error::runtime-reuse: ${message}`);
  process.exit(1);
}

/** Text from elsewhere as part of one line, so it can't add an output or a workflow command. */
const oneLine = (raw: string) => raw.replace(/[\s\p{Cc}\p{Cf}]+/gu, " ").trim().slice(0, 600);

function emit(lines: string): void {
  process.stdout.write(lines);
  const output = process.env["GITHUB_OUTPUT"];
  if (output) appendFileSync(output, lines);
}

const { values } = parseArgs({ options: { platform: { type: "string" }, commit: { type: "string" }, out: { type: "string" } } });
const platform = values.platform ?? "";
if (platform !== "linux" && platform !== "windows") fail(`--platform ${platform || "(missing)"} isn't linux or windows`);
const commit = values.commit ?? "";
if (!/^[0-9a-f]{40}$/.test(commit)) fail(`--commit ${commit || "(missing)"} isn't a full commit hash`);
if (!values.out) fail("--out <dir> is missing");
const out = resolve(values.out);
const outThere = lstatSync(out, { throwIfNoEntry: false });
if (outThere && !(outThere.isDirectory() && readdirSync(out).length === 0)) fail(`--out ${out} must not exist, or be an empty folder`);
const repo = process.env["GH_REPO"] ?? "";
if (!/^[\w.-]+\/[\w.-]+$/.test(repo)) fail("GH_REPO=<owner/name> isn't set");
const repoId = process.env["GITHUB_REPOSITORY_ID"] ?? "";
if (!/^[1-9][0-9]*$/.test(repoId)) fail("GITHUB_REPOSITORY_ID=<the repository's numeric id> isn't set");

const repoUrl = `https://github.com/${repo}`;
const signer = `${repoUrl}/.github/workflows/dev.yml@refs/heads/master`;
const CERTIFICATE = [
  ["subjectAlternativeName", signer],
  ["buildSignerURI", signer],
  ["buildConfigURI", signer],
  ["issuer", "https://token.actions.githubusercontent.com"],
  ["sourceRepositoryURI", repoUrl],
  ["sourceRepositoryIdentifier", repoId],
  ["sourceRepositoryRef", "refs/heads/master"],
  ["runnerEnvironment", "github-hosted"],
] as const;

const git = (args: readonly string[]) => spawnSync("git", ["--no-replace-objects", ...args], { maxBuffer: 64 * 1024 * 1024 });

/** What git has under every input at a commit, byte for byte; each must be there. */
function inputsAt(at: string): Checked<Buffer> {
  const listings: Buffer[] = [];
  for (const path of INPUTS) {
    const listed = git(["ls-tree", "-r", "-z", "--full-tree", at, "--", path]);
    if (listed.status !== 0) return bad(`git can't list ${path} at ${at}: ${listed.error?.message ?? listed.stderr.toString().trim()}`);
    if (listed.stdout.length === 0) return bad(`${path} isn't there at ${at}`);
    listings.push(listed.stdout);
  }
  return good(Buffer.concat(listings));
}

function gh(args: readonly string[]): Checked<string> {
  const ran = spawnSync("gh", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 600_000 });
  if (ran.status === 0) return good(ran.stdout);
  const said = (ran.error?.message ?? ran.stderr).trim();
  return bad(said || `gh ended with ${ran.status ?? ran.signal}`);
}

/** The master runs that have an artifact of this name, newest first. */
function candidates(name: string): Checked<readonly number[]> {
  const answer = ghApi(`repos/${repo}/actions/artifacts?name=${name}&per_page=100`);
  if (!answer.ok) return bad(answer.error);
  const list: { readonly artifacts?: readonly (Artifact | null)[] } | null = JSON.parse(answer.body);
  const listed = list?.artifacts;
  if (!Array.isArray(listed)) return bad("GitHub's answer has no list of artifacts");
  const artifacts: readonly (Artifact | null)[] = listed;
  const usable = artifacts.flatMap((artifact) => {
    const run = artifact?.workflow_run;
    const id = run?.id ?? 0;
    const fits =
      artifact?.name === name &&
      artifact.expired === false &&
      (artifact.size_in_bytes ?? Infinity) <= MAX_ARTIFACT_BYTES &&
      run?.head_branch === "master" &&
      String(run.repository_id) === repoId &&
      String(run.head_repository_id) === repoId &&
      Number.isSafeInteger(id) &&
      id > 0;
    return fits ? [{ id, made: Date.parse(artifact.created_at ?? "") || 0 }] : [];
  });
  usable.sort((a, b) => b.made - a.made);
  return good([...new Set(usable.map((u) => u.id))].slice(0, MAX_TRIED));
}

function sha256(path: string): string {
  const sum = createHash("sha256");
  const fd = openSync(path, "r");
  const buffer = Buffer.alloc(1 << 20);
  for (let n = readSync(fd, buffer); n > 0; n = readSync(fd, buffer)) sum.update(buffer.subarray(0, n));
  closeSync(fd);
  return sum.digest("hex");
}

/** A small text file of the download; anything bigger than `limit` isn't what it claims to be. */
function text(path: string, limit: number): string {
  return lstatSync(path).size <= limit ? readFileSync(path, "utf8") : "";
}

/** The download is the four files of one package and nothing else: their names. */
function packageFiles(dir: string): Checked<readonly string[]> {
  const entries = readdirSync(dir, { withFileTypes: true });
  const odd = entries.find((entry) => !entry.isFile());
  if (odd) return bad(`${odd.name} isn't a plain file`);
  const names = entries.map((entry) => entry.name);
  const ending = platform === "linux" ? "\\.tar\\.xz" : "\\.zip";
  const archive = new RegExp(`^(libmpv-[0-9A-Za-z.]+-ffmpeg-[0-9A-Za-z.]+-lgpl-${platform}-x64)${ending}$`);
  const [found, second] = names.flatMap((name) => {
    const stem = archive.exec(name)?.[1];
    return stem === undefined ? [] : [{ name, stem }];
  });
  if (!found || second) return bad(`there isn't exactly one ${platform} package among ${names.join(", ") || "no files"}`);
  const wanted = [found.name, `${found.stem}.manifest.json`, `${found.stem}-sources.tar`, "SHA256SUMS"];
  if (names.length !== wanted.length || !wanted.every((name) => names.includes(name))) {
    return bad(`the files aren't exactly ${wanted.join(", ")}: found ${names.join(", ")}`);
  }
  return good(wanted);
}

/** SHA256SUMS lists exactly the other files, each with its real digest. */
function sumsMatch(dir: string, digests: ReadonlyMap<string, string>): boolean {
  const lines = text(join(dir, "SHA256SUMS"), 4096).split("\n");
  if (lines.at(-1) === "") lines.pop();
  const listed = new Map(lines.map((line) => {
    const match = /^([0-9a-f]{64}) {2}(\S+)$/.exec(line);
    return [match?.[2] ?? "", match?.[1] ?? ""] as const;
  }));
  const others = [...digests].filter(([name]) => name !== "SHA256SUMS");
  return lines.length === others.length && listed.size === others.length && others.every(([name, digest]) => listed.get(name) === digest);
}

/** Where one verified attestation says `name` with `digest` was made, or why it doesn't count. */
function origin(element: Verified | null, name: string, digest: string): Checked<Origin> {
  const result = element?.verificationResult;
  const certificate = result?.signature?.certificate;
  if (!certificate) return bad("it has no certificate");
  for (const [field, wanted] of CERTIFICATE) {
    if (certificate[field] !== wanted) return bad(`its ${field} is ${certificate[field] ?? "missing"}, not ${wanted}`);
  }
  const trigger = certificate.buildTrigger;
  if (trigger !== "push" && trigger !== "workflow_dispatch") return bad(`its buildTrigger is ${trigger ?? "missing"}, not a push or a manual run`);
  const made = String(certificate.sourceRepositoryDigest ?? "");
  if (!/^[0-9a-f]{40}$/.test(made) || certificate.buildSignerDigest !== made || certificate.buildConfigDigest !== made) {
    return bad("its source, signer and config digests aren't one commit");
  }
  const run = String(certificate.runInvocationURI ?? "");
  const runs = `${repoUrl}/actions/runs/`;
  if (!run.startsWith(runs) || !/^[0-9]+\/attempts\/[0-9]+$/.test(run.slice(runs.length))) return bad(`its runInvocationURI isn't a run of ${repo}`);
  if (result?.statement?.predicateType !== PREDICATE) return bad("it isn't a provenance statement");
  if (!result.statement.subject?.some((subject) => subject?.name === name && subject.digest?.sha256 === digest)) {
    return bad("its subjects don't have this file's name with this file's digest");
  }
  const now = Date.now();
  const times = result.verifiedTimestamps ?? [];
  const recent = times.every((time) => {
    const stamp = time?.timestamp ?? "";
    // A time without an offset would be read as this machine's.
    const at = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)$/.test(stamp) ? Date.parse(stamp) : Number.NaN;
    return at >= now - MAX_AGE_MS && at <= now + CLOCK_SKEW_MS;
  });
  if (times.length === 0 || !recent) return bad(`its signed time (${times.map((t) => t?.timestamp).join(", ") || "none"}) isn't within the last 14 days`);
  return good({ commit: made, run });
}

/** Every commit and run a file's verified attestations name. */
function attested(path: string, name: string, digest: string): Checked<ReadonlyMap<string, Origin>> {
  const verified = gh(["attestation", "verify", path, "--repo", repo, "--cert-identity", signer, "--source-ref", "refs/heads/master", "--deny-self-hosted-runners", "--predicate-type", PREDICATE, "--format", "json"]);
  if (!verified.ok) return bad(`the provenance of ${name} isn't verified: ${verified.error}`);
  const elements: readonly (Verified | null)[] | null = JSON.parse(verified.value);
  if (!Array.isArray(elements) || elements.length === 0) return bad(`the provenance of ${name} isn't verified: gh listed no attestation`);
  const origins = new Map<string, Origin>();
  let why = "";
  for (const element of elements) {
    const read = origin(element, name, digest);
    if (read.ok) origins.set(`${read.value.commit} ${read.value.run}`, read.value);
    else why ||= read.error;
  }
  return origins.size > 0 ? good(origins) : bad(`no attestation of ${name} counts: ${why}`);
}

/** Downloads one run's artifact into `dir` and checks everything about it. */
function check(runId: number, name: string, dir: string, inputs: Buffer): Checked<Origin> {
  mkdirSync(dir);
  const downloaded = gh(["run", "download", String(runId), "--repo", repo, "--name", name, "--dir", dir]);
  if (!downloaded.ok) return bad(`it couldn't be downloaded: ${downloaded.error}`);
  const files = packageFiles(dir);
  if (!files.ok) return files;
  const digests = new Map(files.value.map((file) => [file, sha256(join(dir, file))]));
  if (!sumsMatch(dir, digests)) return bad("SHA256SUMS doesn't list exactly the other three files with their digests");

  let common: ReadonlyMap<string, Origin> | null = null;
  for (const [file, digest] of digests) {
    const origins = attested(join(dir, file), file, digest);
    if (!origins.ok) return origins;
    common = new Map([...(common ?? origins.value)].filter(([key]) => origins.value.has(key)));
  }
  if (!common || common.size === 0) return bad("no one commit and run made all four files");

  const manifest = files.value.find((file) => file.endsWith(".manifest.json")) ?? "";
  const said: { readonly platform?: string; readonly build?: { readonly commit?: string } } | null = JSON.parse(text(join(dir, manifest), 32 * 1024 * 1024));
  let why = "";
  for (const made of common.values()) {
    const then = inputsAt(made.commit);
    if (git(["merge-base", "--is-ancestor", made.commit, commit]).status !== 0) why ||= `its commit ${made.commit} isn't an ancestor of ${commit}`;
    else if (!then.ok || !then.value.equals(inputs)) why ||= `what decides the runtime changed since its commit ${made.commit}`;
    else if (said?.platform !== `${platform}-x64` || said.build?.commit !== made.commit) why ||= `its manifest isn't of a ${platform}-x64 build of ${made.commit}`;
    else return good(made);
  }
  return bad(why);
}

/** Puts the newest runtime that passes into --out: why it's reused, or why none is. */
function reuse(name: string, inputs: Buffer): Checked<string> {
  const found = candidates(name);
  if (!found.ok) {
    console.log(`::warning::${oneLine(`Earlier runtimes can't be listed (${found.error}), so the runtime is built from source instead.`)}`);
    return bad(`built from source: earlier runtimes can't be listed: ${found.error}`);
  }
  if (found.value.length === 0) {
    console.log(`No master run has a runtime named ${name}, so it is built from source.`);
    return bad(`built from source: no earlier master runtime is named ${name}`);
  }
  mkdirSync(dirname(out), { recursive: true });
  // Beside --out: taking the folder is then one rename, all four files or none.
  const scratch = mkdtempSync(join(dirname(out), ".runtime-reuse-"));
  try {
    let first = "";
    for (const [index, runId] of found.value.entries()) {
      const dir = join(scratch, String(runId));
      let checked: Checked<Origin>;
      try {
        checked = check(runId, name, dir, inputs);
      } catch (error) {
        checked = bad(`it couldn't be checked: ${error instanceof Error ? error.message : String(error)}`);
      }
      if (checked.ok) {
        renameSync(dir, out);
        return good(`built from source by ${checked.value.run.replace(/\/attempts\/[0-9]+$/, "")} at ${checked.value.commit.slice(0, 7)}, provenance verified`);
      }
      first ||= `run ${runId}: ${checked.error}`;
      const next = index + 1 < found.value.length ? "An older one is tried." : "The runtime is built from source instead.";
      console.log(`::warning::${oneLine(`The runtime from run ${runId} is refused: ${checked.error}`)}. ${next}`);
    }
    return bad(`built from source: the earlier runtime was refused (${first})`);
  } finally {
    try {
      rmSync(scratch, { recursive: true, force: true });
    } catch {
      // A leftover download changes nothing; failing here would undo the decision.
    }
  }
}

const inputs = inputsAt(commit);
if (!inputs.ok) fail(`the runtime's inputs can't be read, so nothing is decided: ${inputs.error}`);
const name = `runtime-${platform}-x64-${createHash("sha256").update(inputs.value).digest("hex").slice(0, 16)}`;
emit(`artifact=${name}\n`);

let verdict: Checked<string>;
try {
  verdict = reuse(name, inputs.value);
} catch (error) {
  const message = `built from source: earlier runtimes couldn't be checked: ${error instanceof Error ? error.message : String(error)}`;
  verdict = bad(message);
  console.log(`::warning::${oneLine(message)}`);
}
emit(`why=${oneLine(verdict.ok ? verdict.value : verdict.error)}\nreused=${verdict.ok}\n`);