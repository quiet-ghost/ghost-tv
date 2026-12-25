/**
 * Native video on Windows, proved in a real window: runs mpv-surface's `native_check` example for
 * the healthy path, for quitting while closed to the tray and with each part forced to fail, and
 * checks what each run logged. Then times `playback_timing` with native video and with the window
 * drawing every frame: native may not start later or lose more time.
 *
 * Usage: node scripts/windows/native-video-check.ts --example <native_check.exe> --timing <playback_timing.exe> --out <folder>
 *
 * The example is built with mpv-surface's `faults` feature and has libmpv-2.dll beside it, with
 * Mesa's opengl32.dll on a machine without a GPU. It needs a desktop to show its window on. The
 * clip it plays, each run's log and its last screenshot go into <folder>.
 */
import { closeSync, mkdirSync, openSync, writeFileSync, writeSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { fail, run, runCheck, step, summary } from "./run.ts";

/** Where playback ends up: on the layer, or drawn by the window with Direct3D or with OpenGL. */
type End = "native" | "drawn" | "opengl";

interface Case {
  readonly name: string;
  /** The example's `--scenario` where it isn't `layer` for no fault and `fault` for one. */
  readonly scenario?: "end" | "quit" | "switch";
  /** `MPV_SURFACE_FAULT`; null for a healthy run. */
  readonly fault: string | null;
  readonly end: End;
  /** How often each log line is expected; the playback line's may be one of two. */
  readonly native: readonly number[];
  readonly fallback: number;
  readonly stopped: number;
}

const CASES: readonly Case[] = [
  { name: "healthy", fault: null, end: "native", native: [1], fallback: 0, stopped: 0 },
  { name: "device", fault: "device", end: "opengl", native: [0], fallback: 1, stopped: 0 },
  { name: "renderer", fault: "renderer", end: "opengl", native: [0], fallback: 1, stopped: 0 },
  { name: "layer", fault: "layer", end: "drawn", native: [0], fallback: 1, stopped: 0 },
  { name: "present", fault: "present", end: "drawn", native: [1], fallback: 1, stopped: 0 },
  // The playback line comes with the 30th frame on the layer, which a loaded runner may not reach before the device goes.
  { name: "lost", fault: "lost", end: "opengl", native: [0, 1], fallback: 1, stopped: 1 },
  { name: "lost-end", scenario: "end", fault: "lost", end: "opengl", native: [0, 1], fallback: 1, stopped: 1 },
  { name: "quit", scenario: "quit", fault: null, end: "native", native: [1], fallback: 0, stopped: 0 },
  // Off at first and pressed while playing. It's left on eight times, each long enough to say so, but not on a loaded runner.
  { name: "switch", scenario: "switch", fault: null, end: "native", native: [1, 2, 3, 4, 5, 6, 7, 8], fallback: 0, stopped: 0 },
  { name: "switch-fails", scenario: "switch", fault: "renderer", end: "opengl", native: [0], fallback: 2, stopped: 0 },
  { name: "switch-hangs", scenario: "switch", fault: "hang", end: "drawn", native: [0], fallback: 1, stopped: 0 },
  // The renderer is swapped while the clip, which has no sound, is loading.
  { name: "early", fault: "early", end: "native", native: [1], fallback: 0, stopped: 0 },
  { name: "moved", fault: "moved", end: "native", native: [1], fallback: 0, stopped: 0 },
  { name: "share", fault: "share", end: "native", native: [1], fallback: 0, stopped: 0 },
  { name: "hang", fault: "hang", end: "opengl", native: [0], fallback: 1, stopped: 0 },
];

const NATIVE_LINE = "mpv-surface: video backend in use: native (";
const FALLBACK_LINE = "mpv-surface: video backend in use: offscreen (native isn't available: ";
const STOPPED_LINE = "mpv-surface: mpv's Direct3D renderer stopped; OpenGL draws the video from now on and playback goes on";

const [WIDTH, HEIGHT, FPS, SECONDS, BLOCK] = [160, 90, 30, 40, 16] as const;

/**
 * Raw video, as the runner has no ffmpeg: green over blue, a white block moving right across the
 * middle, and a white bar near the bottom whose length is the time, the full width at the end.
 */
function writeClip(path: string): void {
  const [chromaWidth, chromaHeight] = [WIDTH / 2, HEIGHT / 2];
  const luma = WIDTH * HEIGHT;
  const chroma = chromaWidth * chromaHeight;
  const still = Buffer.alloc(luma + 2 * chroma);
  still.fill(150, 0, luma / 2);
  still.fill(41, luma / 2, luma);
  const split = Math.ceil(chromaHeight / 2) * chromaWidth;
  still.fill(44, luma, luma + split);
  still.fill(240, luma + split, luma + chroma);
  still.fill(21, luma + chroma, luma + chroma + split);
  still.fill(110, luma + chroma + split);
  const top = (HEIGHT - BLOCK) / 2 - 1;
  const [barTop, barEnd] = [76, 84];
  const out = openSync(path, "w");
  try {
    writeSync(out, `YUV4MPEG2 W${WIDTH} H${HEIGHT} F${FPS}:1 Ip A1:1 C420jpeg\n`);
    const frame = Buffer.alloc(still.length);
    for (let i = 0; i < FPS * SECONDS; i++) {
      still.copy(frame);
      const left = (i * 2) % (WIDTH - BLOCK);
      for (let y = top; y < top + BLOCK; y++) frame.fill(235, y * WIDTH + left, y * WIDTH + left + BLOCK);
      for (let y = top / 2; y < (top + BLOCK) / 2; y++) {
        const at = y * chromaWidth + left / 2;
        frame.fill(128, luma + at, luma + at + BLOCK / 2);
        frame.fill(128, luma + chroma + at, luma + chroma + at + BLOCK / 2);
      }
      const bar = Math.floor((i * WIDTH) / (FPS * SECONDS));
      for (let y = barTop; y < barEnd; y++) frame.fill(235, y * WIDTH, y * WIDTH + bar);
      for (let y = barTop / 2; y < barEnd / 2; y++) {
        const at = y * chromaWidth;
        frame.fill(128, luma + at, luma + at + Math.ceil(bar / 2));
        frame.fill(128, luma + chroma + at, luma + chroma + at + Math.ceil(bar / 2));
      }
      writeSync(out, "FRAME\n");
      writeSync(out, frame);
    }
  } finally {
    closeSync(out);
  }
}

/** What was wrong with a run; empty when nothing was. */
function problems(test: Case, status: number | null, timedOut: boolean, stdout: string, stderr: string): string[] {
  const found: string[] = [];
  if (timedOut) found.push("timed out");
  else if (status !== 0) found.push(`exit ${status}`);
  found.push(...stdout.split(/\r?\n/).filter((l) => l.startsWith("FAIL ")));
  const lines = stderr.split(/\r?\n/);
  for (const [what, start, wanted] of [
    ["playback", NATIVE_LINE, test.native],
    ["fallback", FALLBACK_LINE, [test.fallback]],
    ["renderer stopped", STOPPED_LINE, [test.stopped]],
  ] as const) {
    const count = lines.filter((l) => l.startsWith(start)).length;
    if (!wanted.some((n) => n === count)) found.push(`the ${what} line was logged ${count} times, expected ${wanted.join(" or ")}`);
  }
  if (test.stopped > 0 && lines.findIndex((l) => l.startsWith(STOPPED_LINE)) < lines.findIndex((l) => l.startsWith(FALLBACK_LINE))) {
    found.push("the renderer stopped line came before the fallback line");
  }
  return found;
}

/** A clip that changes with every frame, for timing: nothing is read off the screen. */
function writeTimingClip(path: string, width: number, height: number): void {
  const luma = width * height;
  const frame = Buffer.alloc((luma * 3) / 2, 128);
  const out = openSync(path, "w");
  try {
    writeSync(out, `YUV4MPEG2 W${width} H${height} F${FPS}:1 Ip A1:1 C420jpeg\n`);
    for (let i = 0; i < FPS * 6; i++) {
      frame.fill(60 + ((i * 4) % 170), 0, luma);
      writeSync(out, "FRAME\n");
      writeSync(out, frame);
    }
  } finally {
    closeSync(out);
  }
}

/** How much longer than with the window drawing each may take, in milliseconds: a runner's noise. */
const SLACK = new Map([
  ["start", 150],
  ["first-picture", 200],
  ["first-shown", 400],
  ["playing", 100],
  ["behind", 150],
  ["lost-at-first", 150],
  ["lost-in-loops", 200],
  ["lost-in-resizes", 200],
  ["longest-in-resizes", 100],
  ["seek", 200],
  ["switch", 200],
]);
const ROUNDS = 3;
const median = (of: readonly number[]): number => of.toSorted((a, b) => a - b)[Math.floor(of.length / 2)] ?? Number.NaN;

/** Times native video and the window drawing in turn, prints both, and returns where native was slower. */
function timings(program: string, out: string): string[] {
  const [clip, second, shaders] = [join(out, "timing.y4m"), join(out, "timing-2.y4m"), join(out, "shaders")];
  // No smaller than the window: without a GPU the old path reads back no more than the video's size, and native
  // draws the window's.
  writeTimingClip(clip, 480, 270);
  writeTimingClip(second, 640, 360);
  const slower: string[] = [];
  const rows: string[] = [];
  // Made on the window's thread, a player that waits for the window waits for itself. Only the start differs.
  for (const [thread, more] of [["own", ["--second", second]], ["window", ["--start-only"]]] as const) {
    const took = new Map<string, { readonly old: number[]; readonly native: number[] }>();
    for (let round = 1; round <= ROUNDS; round++) {
      for (const mode of round % 2 === 1 ? (["old", "native"] as const) : (["native", "old"] as const)) {
        const name = `timing-${thread}-${mode}-${round}`;
        step(name);
        const native = mode === "native" ? ["--backend", "native", "--shader-cache", shaders] : [];
        const r = run(program, [clip, "--inside", "480x270", "--thread", thread, "--samples", join(out, `${name}.csv`), ...more, ...native], { timeoutMs: 120_000 });
        const log = `${r.stdout}\n--- stderr ---\n${r.stderr}\n--- exit ${r.status} ---\n`;
        writeFileSync(join(out, `${name}.log`), log);
        console.log(log);
        // Rune ends the program with 0 whatever it found.
        const failure = r.timedOut ? "timed out" : r.status === 0 ? /^FAIL.*/m.exec(r.stdout)?.[0] : `exited ${r.status}`;
        if (failure !== undefined) slower.push(`${name}: ${failure}`);
        else if (r.stderr.includes(FALLBACK_LINE)) slower.push(`${name} fell back, so it timed something else`);
        for (const [, what, ms] of r.stdout.matchAll(/^timing (\S+) (-?\d+)/gm)) {
          if (what === undefined || ms === undefined) continue;
          const all = took.get(what) ?? { old: [], native: [] };
          all[mode].push(Number(ms));
          took.set(what, all);
        }
      }
    }
    for (const [what, { old, native }] of took) {
      const slack = SLACK.get(what) ?? 0;
      const ok = median(native) <= median(old) + slack;
      if (!ok) slower.push(`${what} ${median(native)} ms against ${median(old)} ms (player made on ${thread === "own" ? "its own" : "the window's"} thread)`);
      rows.push(`| ${what} | ${thread} | ${old.join(", ")} | ${native.join(", ")} | ${slack} | ${ok ? "ok" : "SLOWER"} |`);
    }
  }
  const table = ["| Timing (ms) | Player's thread | Window draws | Native | Slack | Result |", "| --- | --- | --- | --- | --- | --- |", ...rows].join("\n");
  console.log(`\n${table}`);
  summary(table);
  return slower;
}
await runCheck(async () => {
  if (process.platform !== "win32") fail("native video", "this checks native video on Windows and runs there");
  const { values: args } = parseArgs({ options: { example: { type: "string" }, timing: { type: "string" }, out: { type: "string" } } });
  const example = resolve(args.example ?? fail("native video", "--example <native_check.exe> is required"));
  const timing = resolve(args.timing ?? fail("native video", "--timing <playback_timing.exe> is required"));
  const out = resolve(args.out ?? fail("native video", "--out <folder> is required"));
  mkdirSync(out, { recursive: true });
  const clip = join(out, "clip.y4m");
  writeClip(clip);

  const rows: string[] = [];
  const failed: string[] = [];
  for (const test of CASES) {
    const scenario = test.scenario ?? (test.fault === null ? "layer" : "fault");
    const env = { ...process.env };
    delete env["MPV_SURFACE_FAULT"];
    delete env["MPV_SURFACE_READBACK"];
    if (test.fault !== null) env["MPV_SURFACE_FAULT"] = test.fault;
    // A window on a runner's desktop, and llvmpipe, both fail now and then.
    const tries = test.fault === null ? 3 : 2;
    let found: string[] = [];
    let attempt = 0;
    do {
      attempt++;
      step(`${test.name}: try ${attempt} of ${tries}`);
      const shot = join(out, `${test.name}-${attempt}.bmp`);
      const r = run(example, [clip, "--scenario", scenario, "--expect", test.end, "--shot", shot], { env, timeoutMs: 150_000 });
      const log = `${r.stdout}\n--- stderr ---\n${r.stderr}\n--- exit ${r.status} ---\n`;
      writeFileSync(join(out, `${test.name}-${attempt}.log`), log);
      console.log(log);
      found = problems(test, r.status, r.timedOut, r.stdout, r.stderr);
      if (found.length > 0) console.log(`::warning::${test.name}, try ${attempt} of ${tries}: ${found.join("; ")}`);
    } while (found.length > 0 && attempt < tries);
    if (found.length > 0) failed.push(test.name);
    const why = found.join("; ").replaceAll("|", "\\|");
    rows.push(`| ${test.name} | ${test.end} | ${found.length === 0 ? "passed" : "FAILED"} | ${attempt} | ${why} |`);
  }

  const table = ["| Native video run | Ends up | Result | Tries | Why |", "| --- | --- | --- | --- | --- |", ...rows].join("\n");
  console.log(`\n${table}`);
  summary(table);
  failed.push(...timings(timing, out));
  if (failed.length > 0) fail("native video", `failed: ${failed.join("; ")}`);
});
