import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { type ToolsList, buildList, changed, decodeList, nextSequence, parseSums, repackName, streamlinkAsset, validVersion } from "./lib.ts";
import { jsonError, smoke, streamsFound, videoResolved } from "./smoke.ts";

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

function run(command: string, args: readonly string[]): Ran {
  const r = spawnSync(command, args, { encoding: "utf8" });
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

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
  assert.equal(repackName("windows-x86_64", "8.6.3-1"), "streamlink-8.6.3-1-windows-x86_64.zip");
});

test("versions are the app's", () => {
  for (const ok of ["2026.11.23", "8.6.3-1", "2026.01.05"]) assert.ok(validVersion(ok), ok);
  for (const bad of ["v8.6.3", "nightly", "2026.11.23.dev", "../1", ""]) assert.ok(!validVersion(bad), bad);
});

const artifact = (sha: string) => ({ url: "https://github.com/x/y/releases/download/t/f.zip", size: 1, sha256: sha, exe: "x" });
const entry = (version: string, rollback: boolean, sha: string) => ({ version, rollback, source: "https://github.com/x/y/releases/tag/t", targets: { "linux-x86_64": artifact(sha), "windows-x86_64": artifact(sha) } });

test("the sequence only goes up", () => {
  assert.equal(nextSequence(1_000.7, null), 1000);
  const published = buildList(null, { "yt-dlp": entry("1", false, "a") }, 5000);
  assert.equal(nextSequence(4000, published), 5001, "a clock behind the published list");
  assert.equal(nextSequence(9000, published), 9000);
});

test("a list is new only when it offers something new", () => {
  const first = buildList(null, { "yt-dlp": entry("2026.11.23", false, "a"), streamlink: entry("8.6.3-1", false, "s") }, 100);
  assert.ok(changed(null, first));
  const same = buildList(first, { "yt-dlp": entry("2026.11.23", false, "a"), streamlink: entry("8.6.3-1", false, "other repack bytes") }, 200);
  assert.ok(!changed(first, same), "a repack of the same version isn't new");
  assert.equal(same.tools["streamlink"]?.targets["linux-x86_64"]?.sha256, "s", "and keeps the published artifact");
  assert.ok(same.sequence > first.sequence);
  assert.ok(changed(first, buildList(first, { "yt-dlp": entry("2026.12.01", false, "b"), streamlink: entry("8.6.3-1", false, "s") }, 300)), "a new version");
  assert.ok(changed(first, buildList(first, { "yt-dlp": entry("2026.11.23", true, "a"), streamlink: entry("8.6.3-1", false, "s") }, 300)), "a hold");
});

test("the smoke test's checks read the tools' JSON", () => {
  assert.equal(videoResolved(JSON.stringify({ id: "BaW_jenozKc", formats: [{ format_id: "18" }] }), "BaW_jenozKc"), null);
  assert.match(videoResolved(JSON.stringify({ id: "BaW_jenozKc", formats: [] }), "BaW_jenozKc") ?? "", /no formats/);
  assert.match(videoResolved(JSON.stringify({ id: "other", formats: [{ format_id: "18" }] }), "BaW_jenozKc") ?? "", /answered for other/);
  assert.match(videoResolved("not json", "x") ?? "", /isn't a video/);
  assert.equal(streamsFound(JSON.stringify({ plugin: "twitch", streams: { best: { type: "hls" } } })), null);
  assert.match(streamsFound(JSON.stringify({ streams: {} })) ?? "", /no streams/);
  assert.match(streamsFound(JSON.stringify({ error: "No playable streams found" })) ?? "", /no streams/);
  assert.equal(jsonError(JSON.stringify({ error: "No playable streams found on this URL" })), "No playable streams found on this URL");
  assert.equal(jsonError("{}"), undefined);
});

function config(channels: readonly string[]): string {
  const path = join(scratch, `config-${channels.join("-")}.json`);
  const base = JSON.parse(readFileSync(join(here, "tools.config.json"), "utf8"));
  writeFileSync(path, JSON.stringify({ ...base, smoke: { videos: ["vid1", "vid2"], channels } }));
  return path;
}

test("the smoke test passes with working tools, both yt-dlp paths and one live channel", () => {
  const log = join(scratch, "ytdlp.log");
  // Echoes the last argument (the id) back as a video; records how it was asked.
  const ytdlp = script("yt-dlp-ok", `echo "$*" >> ${log}\nfor a; do id=$a; done\necho "{\\"id\\": \\"$id\\", \\"formats\\": [{\\"format_id\\": \\"18\\"}]}"`);
  const streamlink = script("streamlink-ok", `case "$2" in *offline*) echo '{"error": "No playable streams found"}'; exit 1;; esac\necho '{"plugin": "twitch", "streams": {"best": {"type": "hls"}}}'`);
  const checks = smoke(config(["offline-channel", "live-channel"]), ytdlp, streamlink, "/opt/qjs", 10);
  assert.deepEqual(checks.map((c) => c.ok), [true, true, true, true, true], JSON.stringify(checks));
  const calls = readFileSync(log, "utf8").trim().split("\n");
  assert.equal(calls.length, 4);
  assert.ok(calls[0]?.includes("youtube:player_client=visionos") && calls[0].endsWith("-- vid1"), calls[0]);
  assert.ok(calls[1]?.includes("--js-runtimes quickjs:/opt/qjs") && !calls[1].includes("visionos"), calls[1]);
  assert.ok(checks[4]?.detail.includes("offline-channel") && checks[4].detail.includes("live-channel: streams found"));
});

test("the smoke test fails when a tool fails, hangs or nothing is live", () => {
  const ytdlpBad = script("yt-dlp-bad", `echo "ERROR: [youtube] vid2: Sign in to confirm you're not a bot" >&2\nfor a; do id=$a; done\n[ "$id" = vid2 ] && exit 1\necho "{\\"id\\": \\"$id\\", \\"formats\\": [{\\"format_id\\": \\"18\\"}]}"`);
  const offline = script("streamlink-offline", `echo '{"error": "No playable streams found"}'; exit 1`);
  const checks = smoke(config(["a", "b"]), ytdlpBad, offline, "/opt/qjs", 10);
  assert.deepEqual(checks.map((c) => c.ok), [true, true, false, false, false]);
  assert.match(checks[2]?.detail ?? "", /not a bot/);
  assert.match(checks[4]?.detail ?? "", /No playable streams found/, "Streamlink's --json error, from stdout");
  const slow = script("yt-dlp-slow", "sleep 5");
  const timed = smoke(config(["a"]), slow, offline, "/opt/qjs", 1);
  assert.ok(timed.slice(0, 4).every((c) => !c.ok));
  const cli = run(process.execPath, [join(here, "smoke.ts"), "--config", config(["a"]), "--yt-dlp", ytdlpBad, "--streamlink", offline, "--qjs", "/opt/qjs", "--timeout", "10"]);
  assert.equal(cli.status, 1);
  assert.match(cli.stderr, /isn't published/);
  assert.match(cli.stdout, /\| FAIL \| yt-dlp vid2, fast client \|/);
});

function zipDir(dir: string, out: string): void {
  assert.equal(run("sh", ["-c", `cd "${dir}" && zip -q -r -y "${out}" .`]).status, 0);
}

test("repack keeps Streamlink's links inside its folder and is deterministic", () => {
  const root = join(scratch, "squashfs-root");
  mkdirSync(join(root, "usr/bin"), { recursive: true });
  writeFileSync(join(root, "AppRun"), "#!/bin/sh\n");
  chmodSync(join(root, "AppRun"), 0o755);
  writeFileSync(join(root, "usr/bin/python3.15"), "elf");
  symlinkSync("python3.15", join(root, "usr/bin/python"));
  symlinkSync("usr/bin/python3.15", join(root, ".DirIcon"));
  const a = join(scratch, "a", repackName("linux-x86_64", "8.6.3-1"));
  const b = join(scratch, "b", repackName("linux-x86_64", "8.6.3-1"));
  mkdirSync(join(scratch, "a"));
  mkdirSync(join(scratch, "b"));
  const repack = join(here, "repack.sh");
  assert.equal(run(repack, ["linux", root, a]).status, 0);
  assert.equal(run(repack, ["linux", root, b]).status, 0);
  assert.deepEqual(readFileSync(a), readFileSync(b), "the same input gives the same zip");
  const listing = run("unzip", ["-Z", a]).stdout;
  assert.match(listing, /^l.* usr\/bin\/python$/m, "kept as a link");
  assert.match(listing, /^-rwxr-xr-x.* AppRun$/m);
  for (const [name, target] of [["up", "../../etc/passwd"], ["abs", "/etc/passwd"], ["dot", "./x"]] as const) {
    const bad = join(scratch, `bad-${name}`);
    assert.equal(run("cp", ["-a", root, bad]).status, 0);
    symlinkSync(target, join(bad, "escape"));
    const r = run(repack, ["linux", bad, join(scratch, `bad-${name}.zip`)]);
    assert.equal(r.status, 1, name);
    assert.match(r.stderr, /outside its folder/);
  }
});

test("repack drops the Windows build's top folder and FFmpeg", () => {
  const top = join(scratch, "win", "streamlink-8.6.3-1-py315-x86_64");
  mkdirSync(join(top, "bin"), { recursive: true });
  mkdirSync(join(top, "ffmpeg"), { recursive: true });
  writeFileSync(join(top, "bin/streamlink.exe"), "MZ");
  writeFileSync(join(top, "ffmpeg/ffmpeg.exe"), "MZ");
  writeFileSync(join(top, "LICENSE.txt"), "BSD");
  const upstreamZip = join(scratch, "streamlink-8.6.3-1-py315-x86_64.zip");
  zipDir(join(scratch, "win"), upstreamZip);
  const out = join(scratch, repackName("windows-x86_64", "8.6.3-1"));
  assert.equal(run(join(here, "repack.sh"), ["windows", upstreamZip, out]).status, 0);
  const names = run("unzip", ["-Z1", out]).stdout.trim().split("\n");
  assert.deepEqual(names.toSorted(), ["LICENSE.txt", "bin/", "bin/streamlink.exe"]);
});

test("list.ts writes the list the app reads (fixtures/tools.json, also parsed by ghost-update's tests)", () => {
  const dir = join(scratch, "list");
  mkdirSync(dir);
  const zips = ["linux-x86_64", "windows-x86_64"].map((t) => {
    const path = join(dir, `streamlink-8.6.3-1-${t}.zip`);
    writeFileSync(path, `repack for ${t}`);
    return `${t}=${path}`;
  });
  const out = join(dir, "tools.json");
  const args = [join(here, "list.ts"), "--upstream", join(here, "fixtures/upstream.json"), "--repo", "quiet-ghost/ghost-tv", "--now", "1796472000", "--out", out, ...zips.flatMap((z) => ["--streamlink", z])];
  const first = run(process.execPath, args);
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.stdout, /changed=true/);
  const list: ToolsList = decodeList(readFileSync(out, "utf8"));
  assert.equal(readFileSync(out, "utf8"), readFileSync(join(here, "fixtures/tools.json"), "utf8"), "the committed fixture is what list.ts writes");
  assert.equal(list.tools["streamlink"]?.targets["linux-x86_64"]?.url, "https://github.com/quiet-ghost/ghost-tv/releases/download/tools/streamlink-8.6.3-1-linux-x86_64.zip");
  const again = run(process.execPath, [...args.map((a) => (a === out ? join(dir, "again.json") : a)), "--previous", out]);
  assert.match(again.stdout, /changed=false/);
  assert.ok(decodeList(readFileSync(join(dir, "again.json"), "utf8")).sequence > list.sequence);
});