import { spawn, spawnSync } from "node:child_process";
import { closeSync, existsSync, mkdirSync, openSync, readdirSync, writeFileSync, writeSync } from "node:fs";
import { join, resolve } from "node:path";
const out = resolve(process.argv[2] ?? "timing");
mkdirSync(out, { recursive: true });
const one = `${out}/one.y4m`;
{
  const [w, h] = [480, 270];
  const f = Buffer.alloc((w * h * 3) / 2, 128);
  const fd = openSync(one, "w");
  writeSync(fd, `YUV4MPEG2 W${w} H${h} F30:1 Ip A1:1 C420jpeg\n`);
  for (let i = 0; i < 180; i++) { f.fill(60 + ((i * 4) % 170), 0, w * h); writeSync(fd, "FRAME\n"); writeSync(fd, f); }
  closeSync(fd);
}
const kits = "C:\\Program Files (x86)\\Windows Kits\\10\\Debuggers\\x64\\cdb.exe";
console.log("cdb", existsSync(kits), readdirSync("C:\\Program Files (x86)\\Windows Kits\\10").join(" "));
const exe = resolve("target/debug/examples/playback_timing.exe");
const summary: string[] = [];
const go = (name: string, args: string[]): Promise<void> => new Promise((done) => {
  const child = spawn(exe, [one, "--start-only", "--inside", "480x270", "--mpv-log", join(out, `${name}.mpv.txt`), ...args], { env: { ...process.env, MPV_SURFACE_NOTES: "1" } });
  let text = "";
  child.stdout.on("data", (d) => (text += d));
  child.stderr.on("data", (d) => (text += d));
  const timer = setTimeout(() => {
    if (text.includes("timing playing")) return;
    const r = spawnSync(kits, ["-p", String(child.pid), "-y", `srv*C:\\sym*https://msdl.microsoft.com/download/symbols;${resolve("target/debug/examples")}`, "-c", "~*kn 40;.detach;q"], { encoding: "utf8", timeout: 170_000, maxBuffer: 1 << 28 });
    writeFileSync(join(out, `${name}.stacks.txt`), `${r.stdout}\n${r.stderr}\n${r.error ?? ""}`);
  }, 9000);
  const kill = setTimeout(() => child.kill(), 200_000);
  child.on("exit", (code) => {
    clearTimeout(timer); clearTimeout(kill);
    const line = `${name} exit ${code} ${[...text.matchAll(/^timing (\S+) (-?\d+)/gm)].map((m) => `${m[1]} ${m[2]}`).join("; ")} ${/FAIL.*/.exec(text)?.[0] ?? ""}`;
    console.log(line); summary.push(line);
    writeFileSync(join(out, `${name}.log`), text);
    done();
  });
});
for (let i = 1; i <= 25; i++) {
  await go(`own-native-${i}`, ["--backend", "native", "--shader-cache", join(out, `s${i}`)]);
  await go(`win-native-${i}`, ["--backend", "native", "--thread", "window"]);
  if (i % 2 === 0) await go(`own-old-${i}`, ["--backend", "window"]);
}
writeFileSync(join(out, "summary.txt"), summary.join("\n"));