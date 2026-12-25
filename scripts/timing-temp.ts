import { spawnSync } from "node:child_process";
import { closeSync, mkdirSync, openSync, writeFileSync, writeSync } from "node:fs";
const out = process.argv[2] ?? "timing";
mkdirSync(out, { recursive: true });
const clip = (path: string, w: number, h: number): string => {
  const f = Buffer.alloc((w * h * 3) / 2, 128);
  const fd = openSync(path, "w");
  writeSync(fd, `YUV4MPEG2 W${w} H${h} F30:1 Ip A1:1 C420jpeg\n`);
  for (let i = 0; i < 180; i++) { f.fill(60 + ((i * 4) % 170), 0, w * h); writeSync(fd, "FRAME\n"); writeSync(fd, f); }
  closeSync(fd);
  return path;
};
const [one, two] = [clip(`${out}/one.y4m`, 480, 270), clip(`${out}/two.y4m`, 320, 180)];
const cases: [string, string[], Record<string, string>][] = [
  ["old", ["--backend", "window"], {}],
  ["native-0", ["--backend", "native", "--shader-cache", `${out}/s`], {}],
  ["native-150", ["--backend", "native", "--shader-cache", `${out}/s`], { MPV_SURFACE_SETTLE: "150" }],
  ["native-300", ["--backend", "native", "--shader-cache", `${out}/s`], { MPV_SURFACE_SETTLE: "300" }],
];
for (let round = 1; round <= 3; round++) {
  for (const [name, args, env] of cases) {
    const r = spawnSync("target/debug/examples/playback_timing.exe", [one, "--second", two, "--inside", "480x270", "--samples", `${out}/${name}-${round}.csv`, ...args], { encoding: "utf8", timeout: 100_000, env: { ...process.env, ...env, MPV_SURFACE_NOTES: "1" } });
    writeFileSync(`${out}/${name}-${round}.log`, `${r.stdout}\n--- stderr\n${r.stderr}\n--- exit ${r.status}\n`);
    console.log(name, round, r.status, r.stdout.replaceAll("timing ", "").replaceAll(/\r?\n/g, "; "));
  }
  for (const [name, args] of cases.slice(0, 2)) {
    const r = spawnSync("target/debug/examples/playback_timing.exe", [one, "--thread", "window", "--start-only", "--inside", "480x270", "--samples", `${out}/w-${name}-${round}.csv`, ...args], { encoding: "utf8", timeout: 100_000, env: { ...process.env, MPV_SURFACE_NOTES: "1" } });
    writeFileSync(`${out}/w-${name}-${round}.log`, `${r.stdout}\n--- stderr\n${r.stderr}\n--- exit ${r.status}\n`);
    console.log("window thread", name, round, r.status, r.stdout.replaceAll("timing ", "").replaceAll(/\r?\n/g, "; "));
  }
}