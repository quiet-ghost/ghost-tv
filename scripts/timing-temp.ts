import { spawnSync } from "node:child_process";
import { closeSync, mkdirSync, openSync, writeFileSync, writeSync } from "node:fs";
import { join, resolve } from "node:path";
const out = resolve(process.argv[2] ?? "timing");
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
const lines: string[] = [];
const go = (name: string, args: string[]): void => {
  const r = spawnSync("target/debug/examples/playback_timing.exe", [one, "--inside", "480x270", "--samples", join(out, `${name}.csv`), ...args], { encoding: "utf8", timeout: 100_000 });
  writeFileSync(join(out, `${name}.log`), `${r.stdout}\n--- stderr\n${r.stderr}\n--- exit ${r.status}\n`);
  lines.push(`${name}: ${r.stdout.replaceAll("timing ", "").replaceAll(/\r?\n/g, "; ")}`);
  console.log(lines.at(-1));
};
const cache = ["--shader-cache", join(out, "s")];
for (let i = 1; i <= 4; i++) {
  go(`full-old-${i}`, ["--second", two]);
  go(`full-native-${i}`, ["--second", two, "--backend", "native", ...cache]);
}
for (let i = 1; i <= 30; i++) {
  go(`cached-own-${i}`, ["--start-only", "--backend", "native", ...cache]);
  go(`cached-window-${i}`, ["--start-only", "--backend", "native", "--thread", "window", ...cache]);
  if (i % 3 === 0) go(`uncached-own-${i}`, ["--start-only", "--backend", "native"]);
  if (i % 3 === 0) go(`old-own-${i}`, ["--start-only"]);
  if (i % 3 === 0) go(`old-window-${i}`, ["--start-only", "--thread", "window"]);
}
writeFileSync(join(out, "summary.txt"), lines.join("\n"));