import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { MAX_SEQUENCE, POINTER_URL, RELEASES, type ToolsList, allowedUrl, archiveProblems, buildList, changed, decodeConfig, decodeList, nextSequence, parseSums, problems, repackName, retention, streamlinkAsset, tagOfUrl, tagSequence, validVersion } from "./lib.ts";
import { type Check, classify, compare, gate, jsonError, runChecks, streamsFound, videoResolved } from "./smoke.ts";
import { type Release, ageHours, checkRelease, chooseTag, listableHours, onlyAsset, sameTag, verifySums } from "./upstream-check.ts";

const here = import.meta.dirname;
const scratch = mkdtempSync(join(tmpdir(), "ghost-tv-tools-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

function script(name: string, body: string): string {
  const path = join(scratch, name);
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
  return path;
}

interface Ran {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

function run(command: string, args: readonly string[], env?: NodeJS.ProcessEnv): Ran {
  const r = spawnSync(command, args, { encoding: "utf8", env: env ?? process.env });
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

const has = (tool: string) => run("sh", ["-c", `command -v ${tool}`]).status === 0;

test("yt-dlp's checksums are read line by line", () => {
  const sums = parseSums(`${"a".repeat(64)}  yt-dlp_linux.zip\n${"b".repeat(64)} *yt-dlp_win.zip\nnot a line\n`);
  assert.equal(sums.get("yt-dlp_linux.zip"), "a".repeat(64));
  assert.equal(sums.get("yt-dlp_win.zip"), "b".repeat(64));
  assert.equal(sums.size, 2);
});

test("Streamlink's builds are picked by name, without FFmpeg", () => {
  const names = [
    "streamlink+ffmpeg-8.6.3-1-cp315-cp315-manylinux_2_28_x86_64.AppImage",
    "streamlink-8.6.3-1-cp315-cp315-manylinux_2_28_aarch64.AppImage",
    "streamlink-8.6.3-1-cp315-cp315-manylinux_2_28_x86_64.AppImage",
    "streamlink-8.6.3-1-cp315-cp315-manylinux_2_28_x86_64.AppImage.zsync",
    "streamlink-8.6.3-1-py315-x86_64.exe",
    "streamlink-8.6.3-1-py315-x86_64.zip",
  ];
  assert.equal(streamlinkAsset("linux-x86_64", "8.6.3-1", names), "streamlink-8.6.3-1-cp315-cp315-manylinux_2_28_x86_64.AppImage");
  assert.equal(streamlinkAsset("windows-x86_64", "8.6.3-1", names), "streamlink-8.6.3-1-py315-x86_64.zip");
  assert.equal(streamlinkAsset("linux-x86_64", "8.6.4-1", names), undefined, "another version");
  assert.equal(streamlinkAsset("linux-x86_64", "8.6.3-1", [...names, "streamlink-8.6.3-1-cp314-cp314-manylinux_2_28_x86_64.AppImage"]), undefined, "two candidates is an error");
  assert.equal(repackName("windows-x86_64", "8.6.3-1", "0a23f2d238da1719778e"), "streamlink-8.6.3-1-windows-x86_64-0a23f2d238da.zip", "named by its hash");
});

test("versions are the app's", () => {
  for (const ok of ["2026.11.23", "8.6.3-1", "2026.01.05"]) assert.ok(validVersion(ok), ok);
  for (const bad of ["v8.6.3", "nightly", "2026.11.23.dev", "../1", ""]) assert.ok(!validVersion(bad), bad);
});

const SHA = "a".repeat(64);
const yt = (sha = SHA) => ({ url: `https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp_linux.zip`, size: 10, sha256: sha, exe: "yt-dlp_linux" });
const sl = (sha = SHA, tag = "tools-1") => ({ url: `https://github.com/quiet-ghost/ghost-tv/releases/download/${tag}/streamlink-8.6.3-1-linux-x86_64-${sha.slice(0, 12)}.zip`, size: 10, sha256: sha, exe: "AppRun", upstream_sha256: "c".repeat(64) });
const entries = (ytVersion = "2026.11.23", rollback = false, slSha = SHA) => ({
  "yt-dlp": { version: ytVersion, rollback, source: "https://github.com/yt-dlp/yt-dlp/releases/tag/x", targets: { "linux-x86_64": yt() } },
  streamlink: { version: "8.6.3-1", rollback: false, source: "https://github.com/streamlink/streamlink-appimage/releases/tag/x", targets: { "linux-x86_64": sl(slSha) } },
});

test("the sequence only goes up, within the app's bound", () => {
  assert.equal(nextSequence(1_000.7, null), 1000);
  const published = buildList(5000, entries(), 5000);
  assert.equal(nextSequence(4000, published), 5001, "a clock behind the published list");
  assert.equal(nextSequence(9000, published), 9000);
  assert.equal(nextSequence(9000, published, 9500), 9501, "past every tools-* tag: a deleted one's can't be used again");
  const text = (n: number) => JSON.stringify({ ...published, sequence: n });
  assert.equal(decodeList(text(MAX_SEQUENCE)).sequence, MAX_SEQUENCE);
  assert.throws(() => decodeList(text(1_796_472_000_000)), /sequence/, "milliseconds");
});

test("a new list takes nothing from the published one but its sequence", () => {
  const published = buildList(100, entries("2026.11.23", false, "d".repeat(64)), 100);
  // A planted list pointing Streamlink elsewhere, same version: none of it carries over.
  const planted = { ...published, tools: { ...published.tools, streamlink: { ...entries().streamlink, targets: { "linux-x86_64": { ...sl(), url: "https://github.com/attacker/x/releases/download/t/s.zip" } } } } } satisfies ToolsList;
  const next = buildList(nextSequence(200, planted), entries(), 200);
  assert.equal(next.tools["streamlink"]?.targets["linux-x86_64"]?.url, sl().url, "this run's URL");
  assert.equal(next.sequence, 200);
  assert.ok(!changed(buildList(1, entries(), 1), buildList(2, entries(), 2)), "the same upstream files aren't new");
  assert.ok(!changed(buildList(1, entries(), 1), buildList(2, { ...entries(), streamlink: { ...entries().streamlink, targets: { "linux-x86_64": sl(SHA, "tools-2") } } }, 2)), "nor the same repack in another release");
  assert.ok(changed(published, buildList(300, entries("2026.12.01"), 300)), "a new version");
  assert.ok(changed(published, buildList(300, entries("2026.11.23", true), 300)), "a hold");
});

/** `l` with `tool`'s targets replaced by `a` alone. */
function withTarget(tool: "yt-dlp" | "streamlink", target: string, a: ReturnType<typeof yt>): (l: ToolsList) => ToolsList {
  return (l) => {
    const entry = l.tools[tool];
    if (entry === undefined) throw new Error(`no ${tool}`);
    return { ...l, tools: { ...l.tools, [tool]: { ...entry, targets: { [target]: a } } } };
  };
}

test("the app's rules for a list and its archives", () => {
  const ok = buildList(1_796_472_000, entries(), 1_796_472_000);
  assert.deepEqual(problems(ok), []);
  const bad = (edit: (l: ToolsList) => ToolsList) => problems(edit(structuredClone(ok)));
  assert.equal(bad(withTarget("yt-dlp", "linux-x86_64", { ...yt(), url: "https://github.com/attacker/yt-dlp/releases/download/x/y.zip" })).length, 1, "another repository");
  assert.equal(bad(withTarget("streamlink", "linux-x86_64", { ...sl(), url: "https://github.com/yt-dlp/yt-dlp/releases/download/x/s.zip" })).length, 1, "a tool's file from the other prefix");
  assert.equal(bad(withTarget("yt-dlp", "linux-x86_64", { ...yt(), size: 600 * 1024 * 1024 })).length, 1, "over 512 MiB");
  assert.equal(bad(withTarget("yt-dlp", "windows-x86_64", { ...yt(), exe: "yt-dlp" })).length, 1, "a Windows program without .exe");
  assert.equal(bad(withTarget("yt-dlp", "linux-x86_64", { ...yt(), exe: "../x" })).length, 1);
  assert.equal(bad((l) => ({ ...l, sequence: MAX_SEQUENCE + 1 })).length, 1);
  assert.ok(!allowedUrl("yt-dlp", "https://github.com/yt-dlp/yt-dlp/releases/download/x/../../y.zip", 1));
  assert.equal(bad(withTarget("streamlink", "linux-x86_64", sl(SHA, "tools-1796472001"))).length, 1, "from a later list's release");
  assert.deepEqual(archiveProblems("a.zip", 4812, 118_590_570), []);
  assert.equal(archiveProblems("a.zip", 20_001, 1).length, 1);
  assert.equal(archiveProblems("a.zip", 1, 2 * 1024 * 1024 * 1024).length, 1);
});

const ours = (url: string, sequence = 1_796_472_000) => allowedUrl("streamlink", url, sequence);

test("our files come only from tools-<sequence> releases, as the app reads them", () => {
  assert.ok(ours(`${RELEASES}tools-1796472000/s.zip`));
  assert.ok(ours(`${RELEASES}tools-1/s.zip`), "an earlier list's release");
  assert.ok(ours(`${RELEASES}tools-100000000000/s.zip`, MAX_SEQUENCE));
  for (const tag of ["tools", "tools-", "tools-0x1", "tools--1", "tools-+1", "tools-0", "tools-01", "tools-1-evil", "tools-1%2f", "TOOLS-1", "tools-1000000000000", "tools-100000000001", "tools-1796472001"]) {
    assert.ok(!ours(`${RELEASES}${tag}/s.zip`), tag);
  }
  for (const url of [`${RELEASES}tools-1/../tools-2/s.zip`, `${RELEASES}tools-1/a/b.zip`, `${RELEASES}tools-1/`, `${RELEASES}tools-1/..`, `${RELEASES}tools-1/s.zip?x=1`, `${RELEASES}tools-1`, "https://github.com/quiet-ghost/ghost-tv-evil/releases/download/tools-1/s.zip"]) {
    assert.ok(!ours(url), url);
  }
  assert.equal(tagSequence("tools-1796472000"), 1_796_472_000);
  assert.equal(tagOfUrl(`${RELEASES}tools-5/s.zip`), "tools-5");
  assert.equal(tagOfUrl("https://github.com/yt-dlp/yt-dlp/releases/download/x/y.zip"), null);
  assert.equal(POINTER_URL, "https://raw.githubusercontent.com/quiet-ghost/ghost-tv/tools-list/latest", "the app's POINTER_URL");
});

test("retention keeps the two lists and what they point into, and deletes only after a verified list", () => {
  const list = (sequence: number, repackTag: string) => buildList(sequence, { ...entries(), streamlink: { ...entries().streamlink, targets: { "linux-x86_64": sl(SHA, repackTag) } } }, sequence);
  const previous = list(20, "tools-10");
  const next = list(30, "tools-10");
  const existing = ["tools-5", "tools-10", "tools-15", "tools-20", "tools-25", "tools-x", "v0.1.0"];
  assert.deepEqual(retention(next, previous, existing), { keep: ["tools-10", "tools-20", "tools-30"], delete: ["tools-15", "tools-25", "tools-5"] });
  assert.deepEqual(retention(next, null, existing), { keep: ["tools-10", "tools-30"], delete: [] }, "no verified previous list: nothing deleted");
  const moved = list(30, "tools-30");
  assert.deepEqual(retention(moved, previous, existing).keep, ["tools-10", "tools-20", "tools-30"], "the previous list's repack release stays while it is the previous list");
  assert.deepEqual(retention(list(40, "tools-40"), moved, ["tools-10", "tools-20", "tools-30"]).delete, ["tools-10", "tools-20"], "then goes");
});

test("the config holds the age rule's defaults", () => {
  const settings = decodeConfig(readFileSync(join(here, "tools.config.json"), "utf8"));
  assert.deepEqual(settings.min_age_hours, { "yt-dlp": 0, streamlink: 72 });
  assert.ok(!settings.smoke.channels.includes("monstercat"), "the channel that was offline in every run is gone");
});

// ── The smoke test ────────────────────────────────────────────────────────────────────────

test("checks are pass, inconclusive or broken", () => {
  assert.equal(classify(true, ""), "pass");
  for (const blocked of ["ERROR: [youtube] x: Sign in to confirm you’re not a bot", "ERROR: [youtube] x: Video unavailable. This content isn’t available.", "This video is unavailable", "No playable streams found on this URL: twitch.tv/x"]) {
    assert.equal(classify(false, blocked), "inconclusive", blocked);
  }
  for (const broken of ["ERROR: [youtube] x: Failed to extract any player response", "nsig extraction failed", "ERROR: n challenge solving failed", "exit SIGSEGV: ", "spawnSync /x ETIMEDOUT", "its output isn't a video"]) {
    assert.equal(classify(false, broken), "broken", broken);
  }
});

const check = (group: Check["group"], outcome: Check["outcome"], key = `${group}:x`): Check => ({ key, group, name: key, outcome, detail: outcome });

test("a failure the baseline shares is the environment, not the build", () => {
  assert.equal(compare(check("fast", "broken"), check("fast", "broken")).outcome, "inconclusive");
  assert.equal(compare(check("fast", "broken"), check("fast", "inconclusive")).outcome, "inconclusive");
  assert.equal(compare(check("fast", "broken"), check("fast", "pass")).outcome, "broken", "the baseline works: the build is broken");
  assert.equal(compare(check("fast", "broken"), undefined).outcome, "broken");
  assert.equal(compare(check("fast", "pass"), check("fast", "broken")).outcome, "pass");
});

test("the gate wants one pass per path and nothing broken", () => {
  const all = [check("fast", "pass"), check("default", "pass"), check("streamlink", "pass")];
  assert.equal(gate(all), "pass");
  assert.equal(gate([...all, check("fast", "inconclusive", "fast:y")]), "pass", "a blocked second video doesn't hold it up");
  assert.equal(gate([...all, check("default", "broken", "default:y")]), "broken");
  assert.equal(gate([check("fast", "pass"), check("default", "inconclusive"), check("streamlink", "pass")]), "inconclusive");
  assert.equal(gate([check("fast", "inconclusive"), check("default", "inconclusive"), check("streamlink", "inconclusive")]), "inconclusive");
});

test("the smoke test's outputs are read from the tools' JSON", () => {
  assert.equal(videoResolved(JSON.stringify({ id: "vid1", formats: [{ format_id: "18" }] }), "vid1"), null);
  assert.match(videoResolved(JSON.stringify({ id: "vid1", formats: [] }), "vid1") ?? "", /no formats/);
  assert.match(videoResolved(JSON.stringify({ id: "other", formats: [{ format_id: "18" }] }), "vid1") ?? "", /answered for other/);
  assert.match(videoResolved("not json", "x") ?? "", /isn't a video/);
  assert.equal(streamsFound(JSON.stringify({ plugin: "twitch", streams: { best: { type: "hls" } } })), null);
  assert.match(streamsFound(JSON.stringify({ streams: {} })) ?? "", /no streams/);
  assert.equal(jsonError(JSON.stringify({ error: "No playable streams found on this URL" })), "No playable streams found on this URL");
  assert.equal(jsonError("{}"), undefined);
});

function config(videos: readonly string[], channels: readonly string[]): string {
  const path = join(scratch, `config-${videos.join("-")}-${channels.join("-")}.json`);
  const base = JSON.parse(readFileSync(join(here, "tools.config.json"), "utf8"));
  writeFileSync(path, JSON.stringify({ ...base, smoke: { videos, channels } }));
  return path;
}

/** A yt-dlp stub: answers each id in `ok`, fails the rest with `message`. */
function ytdlp(name: string, ok: readonly string[], message: string): string {
  const cases = ok.map((id) => `  ${id}) echo "{\\"id\\": \\"${id}\\", \\"formats\\": [{\\"format_id\\": \\"18\\"}]}"; exit 0;;`).join("\n");
  return script(name, `for a; do id=$a; done\ncase "$id" in\n${cases}\nesac\necho "${message}" >&2\nexit 1`);
}

const live = () => script("sl-live", `case "$2" in *offline*) echo '{"error": "No playable streams found on this URL"}'; exit 1;; esac\necho '{"plugin": "twitch", "streams": {"best": {"type": "hls"}}}'`);

test("both yt-dlp paths are run, as the app runs them, with no CI variables", () => {
  const log = join(scratch, "ytdlp.log");
  const recorder = script("yt-dlp-rec", `echo "$* GITHUB_OUTPUT=\${GITHUB_OUTPUT:-unset}" >> ${log}\nfor a; do id=$a; done\necho "{\\"id\\": \\"$id\\", \\"formats\\": [{\\"format_id\\": \\"18\\"}]}"`);
  const old = process.env["GITHUB_OUTPUT"];
  process.env["GITHUB_OUTPUT"] = join(scratch, "out.txt");
  try {
    const found = runChecks(config(["vid1"], ["offline", "chan"]), recorder, live(), "/opt/qjs", 10);
    assert.deepEqual(found.map((c) => [c.key, c.outcome]), [["fast:vid1", "pass"], ["default:vid1", "pass"], ["streamlink:offline", "inconclusive"], ["streamlink:chan", "pass"]]);
  } finally {
    if (old === undefined) delete process.env["GITHUB_OUTPUT"];
    else process.env["GITHUB_OUTPUT"] = old;
  }
  const calls = readFileSync(log, "utf8").trim().split("\n");
  assert.ok(calls[0]?.includes("youtube:player_client=visionos") && calls[0].includes("-- vid1"), calls[0]);
  assert.ok(calls[1]?.includes("--js-runtimes quickjs:/opt/qjs") && !calls[1].includes("visionos"), calls[1]);
  assert.ok(calls.every((c) => c.endsWith("GITHUB_OUTPUT=unset")), "the tools never see GITHUB_OUTPUT");
});

function smokeCli(newYt: string, baseYt: string, videos: readonly string[]): Ran & { result: string } {
  const results = join(scratch, `results-${Math.random()}.json`);
  const r = run(process.execPath, [join(here, "smoke.ts"), "--config", config(videos, ["chan"]), "--qjs", "/opt/qjs", "--timeout", "10", "--yt-dlp", newYt, "--streamlink", live(), "--baseline-yt-dlp", baseYt, "--baseline-streamlink", live(), "--results", results]);
  const read = run(process.execPath, [join(here, "smoke-result.ts"), "--results", results], { ...process.env, GITHUB_OUTPUT: `${results}.out`, GITHUB_STEP_SUMMARY: "" });
  return { ...r, status: read.status, stdout: r.stdout, result: existsSync(`${results}.out`) ? readFileSync(`${results}.out`, "utf8").trim() : "" };
}

test("the smoke result: pass, inconclusive when blocked, broken only against a working baseline", () => {
  const blocked = "ERROR: [youtube] vid2: Sign in to confirm you’re not a bot";
  const pass = smokeCli(ytdlp("new-a", ["vid1"], blocked), ytdlp("base-a", ["vid1"], blocked), ["vid1", "vid2"]);
  assert.equal(pass.status, 0);
  assert.equal(pass.result, "result=pass", "one video per path passed, the other was blocked");
  assert.match(pass.stdout, /\| inconclusive \| yt-dlp vid2, fast client \|/);
  const inconclusive = smokeCli(ytdlp("new-b", [], blocked), ytdlp("base-b", [], blocked), ["vid1"]);
  assert.deepEqual([inconclusive.status, inconclusive.result], [0, "result=inconclusive"], "blocked everywhere: no failure, no publishing");
  const extraction = "ERROR: [youtube] vid1: Failed to extract any player response";
  const shared = smokeCli(ytdlp("new-c", [], extraction), ytdlp("base-c", [], extraction), ["vid1"]);
  assert.deepEqual([shared.status, shared.result], [0, "result=inconclusive"], "the baseline fails the same way: the environment");
  assert.match(shared.stdout, /baseline fails too/);
  const broken = smokeCli(ytdlp("new-d", [], extraction), ytdlp("base-d", ["vid1"], extraction), ["vid1"]);
  assert.deepEqual([broken.status, broken.result], [1, "result=broken"], "the baseline works: the new build is broken");
  const hung = smokeCli(script("new-e", "sleep 5"), ytdlp("base-e", ["vid1"], ""), ["vid1"]);
  assert.equal(hung.result, "result=broken");
  const regressed = smokeCli(ytdlp("new-f", [], blocked.replace("vid2", "vid1")), ytdlp("base-f", ["vid1"], ""), ["vid1"]);
  assert.equal(regressed.result, "result=broken", "blocked for the new build only, twice: a regression");
  assert.match(regressed.stdout, /twice; the baseline passes it/);
});
// ── Upstream checks ──────────────────────────────────────────────────────────────────────

const release = (edit: Partial<Release> = {}): Release => ({
  tag_name: "8.6.3-1",
  html_url: "https://github.com/streamlink/windows-builds/releases/tag/8.6.3-1",
  draft: false,
  prerelease: false,
  immutable: true,
  published_at: "2026-12-01T00:00:00Z",
  assets: [{ name: "a.zip", size: 1, digest: null, browser_download_url: "https://x/a.zip" }],
  ...edit,
});

test("only published, immutable releases with exactly one of each asset", () => {
  checkRelease("r", release());
  assert.throws(() => checkRelease("r", release({ draft: true })), /draft or a prerelease/);
  assert.throws(() => checkRelease("r", release({ prerelease: true })), /draft or a prerelease/);
  assert.throws(() => checkRelease("r", release({ immutable: false })), /immutable/);
  assert.equal(onlyAsset(release(), "a.zip").name, "a.zip");
  assert.throws(() => onlyAsset(release(), "b.zip"), /has no b\.zip/);
  const twice = release().assets[0];
  if (twice === undefined) throw new Error("fixture");
  assert.throws(() => onlyAsset(release({ assets: [twice, twice] }), "a.zip"), /has 2 a\.zip/);
  assert.throws(() => sameTag(release(), release({ tag_name: "8.6.4-1" })), /differ/);
});

function stays(): string {
  return "8.6.2-1";
}

test("a release counts as waiting only once it is listable", () => {
  assert.equal(listableHours("8.6.4-1", "8.6.3-1", undefined, 60, 72, false), 0, "60 h, under Streamlink's 72: nothing could be published yet");
  assert.equal(listableHours("8.6.4-1", "8.6.3-1", undefined, 130, 72, false), 58, "listable for 58 h");
  assert.equal(listableHours("2026.12.06", "2026.11.23", undefined, 50, 0, false), 50, "yt-dlp's 0 h");
  assert.equal(listableHours("8.6.4-1", "8.6.3-1", undefined, 30, 72, true), 30, "waived: listable at once");
  assert.equal(listableHours("8.6.4-1", "8.6.4-1", undefined, 500, 72, false), 0, "already listed");
  assert.equal(listableHours("8.6.4-1", "8.6.3-1", "8.6.2-1", 500, 72, false), 0, "held on purpose");
  assert.equal(listableHours(undefined, undefined, undefined, 500, 0, false), 0);
});

test("a release younger than its minimum age isn't listed yet", () => {
  const now = Date.parse("2026-12-03T00:00:00Z");
  assert.equal(ageHours(release(), now), 48);
  assert.equal(ageHours(release({ published_at: null }), now), 0, "no date counts as new");
  assert.equal(chooseTag(undefined, 48, 72, false, stays), "8.6.2-1", "48 h, under 72: the listed version stays");
  assert.equal(chooseTag(undefined, 80, 72, false, stays), undefined, "old enough: the latest");
  assert.equal(chooseTag(undefined, 1, 0, false, stays), undefined, "yt-dlp's 0 h");
  assert.equal(chooseTag(undefined, 1, 72, true, stays), undefined, "waived for this run");
  assert.equal(chooseTag("8.6.1-1", 1, 72, false, stays), "8.6.1-1", "a hold wins");
});

/** Two throwaway GPG keys, as yt-dlp's would be. */
function gpgKeys(): { home: string; a: string; b: string; keyA: string } | null {
  if (!has("gpg")) return null;
  const home = join(scratch, "gnupg");
  mkdirSync(home, { mode: 0o700 });
  const env = { ...process.env, GNUPGHOME: home };
  const fpr = (uid: string) => {
    run("gpg", ["--batch", "--passphrase", "", "--pinentry-mode", "loopback", "--quick-gen-key", uid, "ed25519", "sign", "never"], env);
    const line = run("gpg", ["--batch", "--with-colons", "--fingerprint", uid], env).stdout.split("\n").find((l) => l.startsWith("fpr:"));
    return line?.split(":")[9] ?? "";
  };
  const a = fpr("Test A <a@example.test>");
  const b = fpr("Test B <b@example.test>");
  const keyA = join(scratch, "a.asc");
  writeFileSync(keyA, run("gpg", ["--batch", "--armor", "--export", a], env).stdout);
  return { home, a, b, keyA };
}

test("yt-dlp's checksums must carry a good signature from its key alone", { skip: !has("gpg") }, () => {
  const keys = gpgKeys();
  if (keys === null) return;
  const env = { ...process.env, GNUPGHOME: keys.home };
  const sums = join(scratch, "SHA2-256SUMS");
  writeFileSync(sums, `${SHA}  yt-dlp_linux.zip\n`);
  const sign = (fpr: string, file: string, out: string) => run("gpg", ["--batch", "--yes", "--local-user", fpr, "--output", out, "--detach-sign", file], env);
  sign(keys.a, sums, join(scratch, "good.sig"));
  assert.equal(verifySums(sums, join(scratch, "good.sig"), keys.keyA, keys.a).get("yt-dlp_linux.zip"), SHA);
  sign(keys.b, sums, join(scratch, "other.sig"));
  assert.throws(() => verifySums(sums, join(scratch, "other.sig"), keys.keyA, keys.a), /isn't signed/, "signed by another key");
  const elsewhere = join(scratch, "elsewhere.txt");
  writeFileSync(elsewhere, "other\n");
  sign(keys.a, elsewhere, join(scratch, "elsewhere.sig"));
  writeFileSync(join(scratch, "two.sig"), Buffer.concat([readFileSync(join(scratch, "good.sig")), readFileSync(join(scratch, "elsewhere.sig"))]));
  assert.throws(() => verifySums(sums, join(scratch, "two.sig"), keys.keyA, keys.a), /isn't signed/, "a good signature beside a bad one");
  const edited = join(scratch, "edited-SUMS");
  writeFileSync(edited, `${"b".repeat(64)}  yt-dlp_linux.zip\n`);
  assert.throws(() => verifySums(edited, join(scratch, "good.sig"), keys.keyA, keys.a), /isn't signed/, "edited after signing");
  assert.throws(() => verifySums(sums, join(scratch, "good.sig"), keys.keyA, keys.b), /key file holds/, "a key file that isn't the configured key");
});

// ── Repacking ─────────────────────────────────────────────────────────────────────────────

function zipDir(dir: string, out: string): void {
  assert.equal(run("sh", ["-c", `cd "${dir}" && zip -q -r -y "${out}" .`]).status, 0);
}

function streamlinkTree(name: string): string {
  const root = join(scratch, name);
  mkdirSync(join(root, "usr/bin"), { recursive: true });
  writeFileSync(join(root, "AppRun"), "#!/bin/sh\n");
  chmodSync(join(root, "AppRun"), 0o755);
  writeFileSync(join(root, "usr/bin/python3.15"), "elf");
  symlinkSync("python3.15", join(root, "usr/bin/python"));
  symlinkSync("usr/bin/python3.15", join(root, ".DirIcon"));
  return root;
}

test("repack keeps Streamlink's links inside its folder and is deterministic", () => {
  const root = streamlinkTree("squashfs-root");
  const repack = join(here, "repack.sh");
  const [a, b] = [join(scratch, "a.zip"), join(scratch, "b.zip")];
  assert.equal(run(repack, ["linux", root, a]).status, 0);
  assert.equal(run(repack, ["linux", root, b]).status, 0);
  assert.deepEqual(readFileSync(a), readFileSync(b), "the same input gives the same zip");
  const listing = run("unzip", ["-Z", a]).stdout;
  assert.match(listing, /^l.* usr\/bin\/python$/m, "kept as a link");
  for (const [name, target] of [["up", "../../etc/passwd"], ["abs", "/etc/passwd"], ["dot", "./x"]] as const) {
    const bad = join(scratch, `bad-${name}`);
    assert.equal(run("cp", ["-a", root, bad]).status, 0);
    symlinkSync(target, join(bad, "escape"));
    const r = run(repack, ["linux", bad, join(scratch, `bad-${name}.zip`)]);
    assert.equal(r.status, 1, name);
    assert.match(r.stderr, /outside its folder/);
  }
});

test("repack reads an AppImage without running it, and refuses anything else", { skip: !has("mksquashfs") || !has("unsquashfs") }, () => {
  const root = streamlinkTree("tree-for-appimage");
  const squash = join(scratch, "tree.sqfs");
  assert.equal(run("mksquashfs", [root, squash, "-quiet", "-noappend", "-all-root"]).status, 0);
  // An ELF64 header with one 64-byte section header ending at byte 128, then the squashfs. Its
  // runtime would fail if run: it's only zeros.
  const header = Buffer.alloc(128);
  header.write("\x7fELF", 0, "latin1");
  header[4] = 2;
  header[5] = 1;
  header.writeBigUInt64LE(64n, 0x28);
  header.writeUInt16LE(64, 0x3a);
  header.writeUInt16LE(1, 0x3c);
  const image = join(scratch, "fake.AppImage");
  writeFileSync(image, Buffer.concat([header, readFileSync(squash)]));
  const fromImage = join(scratch, "from-image.zip");
  const fromTree = join(scratch, "from-tree.zip");
  assert.equal(run(join(here, "repack.sh"), ["linux", image, fromImage]).status, 0);
  assert.equal(run(join(here, "repack.sh"), ["linux", root, fromTree]).status, 0);
  assert.deepEqual(readFileSync(fromImage), readFileSync(fromTree), "the same zip as from the extracted tree");
  const notElf = join(scratch, "not.AppImage");
  writeFileSync(notElf, Buffer.concat([Buffer.from("#!/bin/sh\n"), readFileSync(squash)]));
  assert.match(run(join(here, "repack.sh"), ["linux", notElf, join(scratch, "x.zip")]).stderr, /isn't an AppImage/);
});

test("repack drops the Windows build's top folder and FFmpeg, and refuses links in it", () => {
  const top = join(scratch, "win", "streamlink-8.6.3-1-py315-x86_64");
  mkdirSync(join(top, "bin"), { recursive: true });
  mkdirSync(join(top, "ffmpeg"), { recursive: true });
  writeFileSync(join(top, "bin/streamlink.exe"), "MZ");
  writeFileSync(join(top, "ffmpeg/ffmpeg.exe"), "MZ");
  writeFileSync(join(top, "LICENSE.txt"), "BSD");
  const upstreamZip = join(scratch, "streamlink-8.6.3-1-py315-x86_64.zip");
  zipDir(join(scratch, "win"), upstreamZip);
  const out = join(scratch, "windows.zip");
  assert.equal(run(join(here, "repack.sh"), ["windows", upstreamZip, out]).status, 0);
  assert.deepEqual(run("unzip", ["-Z1", out]).stdout.trim().split("\n").toSorted(), ["LICENSE.txt", "bin/", "bin/streamlink.exe"]);
  symlinkSync("streamlink.exe", join(top, "bin/streamlinkw.exe"));
  const linked = join(scratch, "linked.zip");
  zipDir(join(scratch, "win"), linked);
  const r = run(join(here, "repack.sh"), ["windows", linked, join(scratch, "w2.zip")]);
  assert.equal(r.status, 1);
  assert.match(r.stderr, /refuses links on Windows/);
});

// ── The list ──────────────────────────────────────────────────────────────────────────────

test("list.ts writes the list the app reads (fixtures/tools.json, also parsed by ghost-update's tests)", () => {
  const dir = join(scratch, "list");
  mkdirSync(dir);
  const zip = (t: string) => {
    const tree = join(dir, `tree-${t}`);
    mkdirSync(tree);
    writeFileSync(join(tree, t === "linux-x86_64" ? "AppRun" : "streamlink.exe"), `repack for ${t}`);
    const path = join(dir, `${t}.zip`);
    assert.equal(run("sh", ["-c", `cd "${tree}" && TZ=UTC touch -d @315532800 * && TZ=UTC zip -q -X "${path}" *`]).status, 0);
    return `${t}=${path}`;
  };
  const zips = ["linux-x86_64", "windows-x86_64"].map(zip);
  const out = join(dir, "tools.json");
  const assets = join(dir, "assets");
  const args = [join(here, "list.ts"), "--upstream", join(here, "fixtures/upstream.json"), "--assets", assets, "--now", "1796472000", "--out", out, ...zips.flatMap((z) => ["--streamlink", z])];
  const first = run(process.execPath, args);
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.stdout, /changed=true/);
  const list = decodeList(readFileSync(out, "utf8"));
  const fixture = readFileSync(join(here, "fixtures/tools.json"), "utf8");
  assert.equal(readFileSync(out, "utf8"), fixture, "the committed fixture is what list.ts writes");
  assert.deepEqual(problems(list), [], "and the app's rules accept it");
  const url = list.tools["streamlink"]?.targets["linux-x86_64"]?.url ?? "";
  assert.match(url, /^https:\/\/github\.com\/quiet-ghost\/ghost-tv\/releases\/download\/tools-1796472000\/streamlink-8\.6\.3-1-linux-x86_64-[0-9a-f]{12}\.zip$/, "in the list's own release");
  assert.deepEqual(readdirSync(assets).toSorted(), Object.values(list.tools["streamlink"]?.targets ?? {}).map((t) => t.url.split("/").at(-1)).toSorted(), "each repack under its name");

  // The next list: the same repacks, one confirmed in place in the previous list's release.
  const linux = list.tools["streamlink"]?.targets["linux-x86_64"];
  const reusable = join(dir, "reusable.json");
  writeFileSync(reusable, JSON.stringify({ [linux?.sha256 ?? ""]: linux?.url, ["f".repeat(64)]: `${RELEASES}tools-1/elsewhere.zip` }));
  const existing = join(dir, "existing.txt");
  writeFileSync(existing, "tools-1796472000\ntools-1796480000\ntools-1700000000\nv0.1.0\n");
  const outputs = join(dir, "outputs");
  const assets2 = join(dir, "assets2");
  const again = run(process.execPath, [...args.map((a) => (a === out ? join(dir, "again.json") : a === assets ? assets2 : a)), "--previous", out, "--reusable", reusable, "--existing", existing], { ...process.env, GITHUB_OUTPUT: outputs });
  assert.equal(again.status, 0, again.stderr);
  assert.match(again.stdout, /changed=false/, "the same repack in another release isn't new");
  const next = decodeList(readFileSync(join(dir, "again.json"), "utf8"));
  assert.equal(next.sequence, 1_796_480_001, "past every tools-* tag");
  assert.equal(next.tools["streamlink"]?.targets["linux-x86_64"]?.url, linux?.url, "points at the earlier release");
  assert.match(next.tools["streamlink"]?.targets["windows-x86_64"]?.url ?? "", /\/tools-1796480001\//, "the other is uploaded to the new one");
  assert.deepEqual(readdirSync(assets2), [next.tools["streamlink"]?.targets["windows-x86_64"]?.url.split("/").at(-1)], "only the new repack is in the artifact");
  const written = Object.fromEntries(readFileSync(outputs, "utf8").trim().split("\n").map((l) => [l.slice(0, l.indexOf("=")), l.slice(l.indexOf("=") + 1)]));
  assert.equal(written["tag"], "tools-1796480001");
  assert.equal(written["keep"], "tools-1796472000 tools-1796480001");
  assert.equal(written["delete"], "tools-1700000000 tools-1796480000");
});