/**
 * What the dev build's workflows must keep true, read as text: they're checked nowhere else before
 * they run. A check that finds nothing to compare fails.
 */
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { test } from "node:test";
import { CANNOT_AFFECT_UPDATING } from "./update-tests.ts";

const root = join(import.meta.dirname, "..", "..");
const read = (path: string): string => readFileSync(join(root, path), "utf8");
const workflow = (name: string): string => read(join(".github", "workflows", name));
const indent = (line: string): number => line.length - line.trimStart().length;

/** The lines under the line `head` (matched whole), down to the next one indented no deeper. */
function under(text: string, head: string): readonly string[] {
  const lines = text.split("\n");
  const at = lines.indexOf(head);
  assert.notEqual(at, -1, `no line ${JSON.stringify(head)}`);
  const rest = lines.slice(at + 1);
  const end = rest.findIndex((line) => line.trim() !== "" && indent(line) <= indent(head));
  const block = rest.slice(0, end === -1 ? rest.length : end);
  assert.ok(block.some((line) => line.trim() !== ""), `nothing under ${JSON.stringify(head)}`);
  return block;
}

const job = (file: string, name: string): string => under(workflow(file), `  ${name}:`).join("\n");

test("dev.yml skips a pull request exactly when nothing in it can affect updating", () => {
  const ignored = under(workflow("dev.yml"), "    paths-ignore:")
    .filter((line) => line.trim() !== "")
    .map((line) => line.replace(/^ {6}- /, ""));
  assert.deepEqual(ignored, [...CANNOT_AFFECT_UPDATING]);
});

test("a stable release asks Build for nothing new, and the defaults are what it always did", () => {
  const passed = under(job("release.yml", "build"), "    with:").join("\n");
  assert.match(passed, /^ +trust-cache:/m);
  assert.doesNotMatch(passed, /^ +(runtime-linux|runtime-windows|windows-update-check):/m);
  for (const [name, value] of [["runtime-linux", '""'], ["runtime-windows", '""'], ["windows-update-check", "true"]]) {
    const declared = under(workflow("build.yml"), `      ${name}:`).map((line) => line.trim());
    assert.ok(declared.includes(`default: ${value}`), `${name} defaults to ${value}`);
  }
});

test("only dev.yml's attest job can ask for a signing token", () => {
  const asking: string[] = [];
  const files = readdirSync(join(root, ".github", "workflows")).filter((name) => /\.ya?ml$/.test(name));
  for (const file of files) {
    let section = "";
    let current = "the whole workflow";
    for (const line of workflow(file).split("\n")) {
      if (/^\S/.test(line)) section = line;
      const named = /^ {2}([\w-]+):\s*$/.exec(line)?.[1];
      if (section.startsWith("jobs:") && named !== undefined) current = named;
      if (line.trimStart().startsWith("#")) continue;
      assert.doesNotMatch(line, /write-all/, file);
      if (/id-token["']?\s*:\s*["']?write/.test(line)) asking.push(`${file}: ${current}`);
    }
  }
  assert.deepEqual(asking, ["dev.yml: attest"]);
});

// GitHub checks a called workflow's permissions when the run starts, skipped jobs included, and a
// fork's pull request can't be given any that write.
test("the runtime's workflow and the call of it ask for nothing to write", () => {
  for (const text of [workflow("dev-runtime.yml"), job("dev.yml", "runtime")]) {
    assert.match(text, /^ +attestations: read$/m);
    assert.doesNotMatch(text, /^[^#\n]*(:\s*["']?write\b|write-all)/m);
  }
  assert.match(job("dev.yml", "runtime"), /^ +uses: \.\/\.github\/workflows\/dev-runtime\.yml$/m);
});

// What can sign runs no code from the repository, and only an action pinned by commit. It signs
// after Build, so a runtime the player checks and tests haven't passed with is never reused.
test("the attest job signs on master's channel builds only, once Build passed, with no checkout", () => {
  const attest = job("dev.yml", "attest");
  const actions = [...attest.matchAll(/^[ -]+uses: (\S+)/gm)].map((found) => found[1] ?? "");
  assert.notEqual(actions.length, 0);
  for (const action of actions) assert.match(action, /^actions\/attest@[0-9a-f]{40}$/);
  assert.match(attest, /^ {4}needs: \[plan, runtime, build\]$/m);
  const condition = under(attest, "    if: >-").map((line) => line.trim()).join(" ").trim();
  assert.equal(
    condition,
    "!cancelled() && needs.runtime.result == 'success' && needs.build.result == 'success' && needs.plan.outputs.kind == 'channel' && github.ref == 'refs/heads/master' && (needs.runtime.outputs.linux-made != '' || needs.runtime.outputs.windows-made != '')",
  );
});

test("the jobs whose output gets signed run actions pinned by commit", () => {
  const actions = [...workflow("dev-runtime.yml").matchAll(/^[ -]+uses: (\S+)/gm)].map((found) => found[1] ?? "");
  assert.notEqual(actions.length, 0);
  for (const action of actions) assert.match(action, /^[\w.-]+(\/[\w.-]+)+@[0-9a-f]{40}$/);
});

test("no job waits for the attestation", () => {
  const needs = workflow("dev.yml").split("\n").filter((line) => /^ {4}needs:/.test(line));
  assert.notEqual(needs.length, 0);
  // Each list on its own line, so none is missed.
  for (const line of needs) assert.match(line, /^ {4}needs: (\[[\w-]+(, [\w-]+)*\]|[\w-]+)$/);
  assert.deepEqual(needs.filter((line) => /[ []attest\b/.test(line)), []);
});

test("nothing in the Actions cache can reach a runtime that gets attested", () => {
  // Comments aside.
  const text = workflow("dev-runtime.yml")
    .split("\n")
    .filter((line) => !line.trimStart().startsWith("#"))
    .join("\n");
  assert.match(text, /uses: actions\/setup-node@/);
  assert.doesNotMatch(text, /actions\/cache|\bcache:|rust-cache/);
});

/** The step of `jobText` that starts with or holds the line `marker`. */
function step(jobText: string, marker: string): string {
  const steps = under(jobText, "    steps:").join("\n").split(/^(?= {6}- )/m);
  const found = steps.filter((one) => one.includes(marker));
  assert.equal(found.length, 1, `one step with ${JSON.stringify(marker)}`);
  return found[0] ?? "";
}

/** The `env` and `run` of that step. */
function commands(jobText: string, marker: string): string {
  const kept: string[] = [];
  let inside = false;
  for (const line of step(jobText, marker).split("\n")) {
    // A step's own keys, and the comments between steps, are no deeper than this.
    if (line.trim() !== "" && indent(line) <= 8) inside = /^ {8}(env|run):/.test(line);
    if (inside && line.trim() !== "") kept.push(line);
  }
  assert.ok(kept.some((line) => line.startsWith("        run:")), `${marker} runs something`);
  return kept.join("\n");
}

test("a dev build's runtime is built from source with build.yml's commands", () => {
  const pairs = [
    ["appimage", "linux", ["- id: image", "name: Runtime sources (not cached)", "name: Runtime build (not cached;"]],
    ["runtime-windows", "windows", ["name: Runtime sources (not cached)", "name: Runtime build (not cached;"]],
  ] as const;
  for (const [there, here, markers] of pairs) {
    for (const marker of markers) {
      assert.equal(commands(job("dev-runtime.yml", here), marker), commands(job("build.yml", there), marker), `${here}: ${marker}`);
    }
  }
});

test("the player is checked beside the build with a caller's runtime, else inside it", () => {
  const platforms = [
    ["linux", "appimage", "scripts/appimage/player-check.sh ", "The AppImage's libmpv and FFmpeg libraries are"],
    ["windows", "windows", "scripts/windows/player-check.sh ", "The install's libmpv and FFmpeg DLLs are"],
  ] as const;
  for (const [platform, build, script, compare] of platforms) {
    const input = `inputs.runtime-${platform}`;
    const own = job("build.yml", `player-${platform}`).split("\n");
    assert.ok(own.includes(`    if: ${input} != ''`), `player-${platform} runs with a caller's runtime`);
    // A need that was skipped or failed would skip the check without failing Build.
    assert.deepEqual(own.filter((line) => line.startsWith("    needs:")), []);
    step(own.join("\n"), script);
    const inside = step(job("build.yml", build), script).split("\n");
    assert.ok(inside.includes(`        if: ${input} == ''`), `${build} checks without one`);
    const same = step(job("build.yml", build), `name: ${compare}`).split("\n");
    assert.ok(same.includes(`        if: ${input} != ''`), `${build} compares what ships`);
  }
});

/** The `if` of the job, or of its step, in `text`, written at `depth` spaces. */
function ifLine(text: string, depth: number): string {
  const head = `${" ".repeat(depth)}if: `;
  const found = text.split("\n").find((line) => line.startsWith(head));
  assert.notEqual(found, undefined, "it has a condition");
  return found?.slice(head.length) ?? "";
}

/** Whether Build's inputs meet `when`: parts joined by `&&`, each one of the three used here. */
function holds(when: string, check: boolean, runtime: string): boolean {
  return when.split(" && ").every((part) => {
    if (part === "inputs.windows-update-check") return check;
    if (part === "inputs.runtime-windows == ''") return runtime === "";
    if (part === "inputs.runtime-windows != ''") return runtime !== "";
    return assert.fail(`can't evaluate ${part}`);
  });
}

test("the update check on Windows runs in jobs of its own with a caller's runtime, else where it did", () => {
  const builds = "name: Test builds for the update check";
  const smoke = "name: The in-app update, end to end";
  const inside = ifLine(step(job("build.yml", "windows"), builds), 8);
  assert.equal(ifLine(step(job("build.yml", "smoke-windows"), smoke), 8), inside);
  const apart = ifLine(job("build.yml", "update-builds-windows"), 4);
  // Once with the check asked for, never without: whether or not there's a caller's runtime.
  for (const check of [true, false]) {
    for (const runtime of ["", "digests"]) {
      const places = [inside, apart].filter((when) => holds(when, check, runtime));
      assert.equal(places.length, check ? 1 : 0, `check ${check}, runtime "${runtime}"`);
    }
  }
  assert.ok(!holds(apart, true, ""), "a release has no job of its own for it");
  step(job("build.yml", "update-builds-windows"), builds);
  const own = job("build.yml", "update-windows");
  assert.match(own, /^ {4}needs: \[windows, update-builds-windows\]$/m);
  assert.match(own, /^ +!cancelled\(\) && needs\.windows\.result == 'success' && needs\.update-builds-windows\.result == 'success'$/m);
  // The same command, but for the folder the test builds are in.
  assert.equal(commands(own, smoke).replace("cygpath -w builds", "cygpath -w ci"), commands(job("build.yml", "smoke-windows"), smoke));
});

// The update tests are skipped for most merges; this is what still opens the app's window on Linux.
test("every dev build's window is opened on Linux, whether or not the update tests run", () => {
  const start = job("build.yml", "start-linux");
  assert.match(start, /^ {4}needs: appimage$/m);
  assert.equal(ifLine(start, 4), "inputs.dev-version != ''");
  assert.match(job("dev.yml", "build"), /^ {6}dev-version: \$\{\{ needs\.plan\.outputs\.version \}\}$/m);
});

test("only the update check's test builds are built with another release profile", () => {
  const alone = readdirSync(join(root, ".github", "workflows"))
    .flatMap((name) => workflow(name).split("\n"))
    .filter((line) => !line.trimStart().startsWith("#") && line.includes("--alone"));
  assert.equal(alone.length, 1);
  assert.ok(job("build.yml", "update-builds-windows").includes(alone[0] ?? ""));
  const changing = [".github/workflows", "scripts"]
    .flatMap((folder) => readdirSync(join(root, folder), { recursive: true, withFileTypes: true }))
    .filter((entry) => entry.isFile())
    .map((entry) => relative(root, join(entry.parentPath, entry.name)))
    .filter((path) => path !== relative(root, import.meta.filename) && read(path).includes("CARGO_PROFILE_RELEASE_LTO"));
  assert.deepEqual(changing, [join("scripts", "windows", "update-builds.ts")]);
});

test("everything that decides a reused runtime is in the repository", () => {
  const list = /^const INPUTS[^=]*= \[([^\]]*)\]/m.exec(read("scripts/dev-channel/runtime-reuse.ts"))?.[1] ?? "";
  const inputs = [...list.matchAll(/"([^"]+)"/g)].map((found) => found[1] ?? "");
  assert.notEqual(inputs.length, 0);
  for (const input of inputs) assert.ok(existsSync(join(root, input)), `${input} doesn't exist`);
});
