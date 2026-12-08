/**
 * Checks that a crash or error report from the shipped ghost-tv.exe lets Sentry find its debug
 * files and says nothing else about the PC: it lists one loaded image, `ghost-tv.exe` by its name
 * alone, with the debug ID of the PDB the release uploads, and no folder, user name or drive path
 * anywhere (docs/releasing.md, "Sentry").
 *
 * It unpacks the update zip into an empty profile (`...\AppData\Local\Programs\ghost-tv`, as the
 * setup installs), turns reports on and update checks off in its settings, points the app's DSN at
 * a loopback stand-in, and starts the app with a YouTube worker that ends at once: the app reports
 * that ("The YouTube worker stopped while the app was running") as it would on a person's PC.
 * Nothing reaches Sentry or any other server. The debug ID goes to the job's output, for the Sentry
 * job to compare with the PDB's.
 *
 * Usage: node scripts/windows/report-check.ts <ghost-tv-*-windows-x86_64.zip> [version]
 */
import { spawn } from "node:child_process";
import { appendFileSync, copyFileSync, mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir, userInfo } from "node:os";
import { join, resolve } from "node:path";
import { Option, Schema } from "effect";
import { debugRecordOf } from "./pe.ts";
import { fail, requireThrowawayMachine, run, runCheck, step, summary } from "./run.ts";

/** What the app sends when its worker ends while it runs (`modules/youtube/src/worker.rs`). */
export const WORKER_STOPPED = "The YouTube worker stopped while the app was running";

const ItemHeader = Schema.Struct({ type: Schema.String });
// sentry-rust writes a symbolic image's path and debug ID as `name` and `id`, which Sentry reads
// as `code_file` and `debug_id`; either spelling is read here.
const ListedImage = Schema.Struct({
  name: Schema.optional(Schema.String),
  code_file: Schema.optional(Schema.String),
  id: Schema.optional(Schema.String),
  debug_id: Schema.optional(Schema.String),
  code_id: Schema.optional(Schema.String),
  debug_file: Schema.optional(Schema.String),
  image_addr: Schema.optional(Schema.String),
  image_size: Schema.optional(Schema.Number),
});
const ReportEvent = Schema.Struct({
  release: Schema.optional(Schema.String),
  debug_meta: Schema.optional(Schema.Struct({ images: Schema.Array(ListedImage) })),
});
type ReportEvent = typeof ReportEvent.Type;
const decodeHeader = Schema.decodeUnknownOption(Schema.fromJsonString(ItemHeader));
const decodeEvent = Schema.decodeUnknownOption(Schema.fromJsonString(ReportEvent));

/** An event from an envelope: as parsed, and as sent (to search its text). */
export interface Sent {
  readonly event: ReportEvent;
  readonly text: string;
}

/** The events in a Sentry envelope: the payload after each `{"type":"event"}` item header. */
export function eventsIn(envelope: string): Sent[] {
  const lines = envelope.split("\n");
  return lines.flatMap((line, index) => {
    const text = lines[index + 1] ?? "";
    if (Option.getOrUndefined(decodeHeader(line))?.type !== "event") return [];
    return Option.toArray(decodeEvent(text)).map((event) => ({ event, text }));
  });
}

/** A loaded image as an event lists it in `debug_meta.images`. */
export interface Image {
  readonly codeFile: string;
  readonly debugId: string | undefined;
  readonly codeId: string | undefined;
  readonly debugFile: string | undefined;
  /** Where it's loaded (`0x…`), and how many bytes from there: what Sentry maps a frame's address with. */
  readonly imageAddr: string | undefined;
  readonly imageSize: number | undefined;
}

/** Every image `event` lists with a path. */
export function imagesOf(event: ReportEvent): Image[] {
  return (event.debug_meta?.images ?? []).flatMap((image) => {
    const codeFile = image.code_file ?? image.name;
    return codeFile === undefined ? [] : [{ codeFile, debugId: image.debug_id ?? image.id, codeId: image.code_id, debugFile: image.debug_file, imageAddr: image.image_addr, imageSize: image.image_size }];
  });
}

/** The image of the program named `exe`, alone or after a folder, in any case. */
export function imageOf(event: ReportEvent, exe: string): Image | undefined {
  return imagesOf(event).find((image) => image.codeFile.split(/[\\/]/).at(-1)?.toLowerCase() === exe.toLowerCase());
}

/** What in `text` (what the app sent, JSON) names this machine: any of `folders` (in any case,
 * with either slash, as JSON escapes them), its user's `name`, or a path from a drive letter or a
 * network share, also as a `file:` URL or URL-encoded. */
export function leaksIn(text: string, folders: readonly string[], name: string): string[] {
  const lower = text.toLowerCase();
  const found: string[] = [];
  for (const folder of folders) {
    const back = folder.toLowerCase().replaceAll("/", "\\");
    if ([JSON.stringify(back).slice(1, -1), back, back.replaceAll("\\", "/")].some((form) => lower.includes(form))) found.push(`the folder ${folder}`);
  }
  if (name.length >= 3 && lower.includes(name.toLowerCase())) found.push(`the user name ${name}`);
  const paths: ReadonlyArray<readonly [string, RegExp]> = [
    // Not after a letter, digit, slash or dot: `https://x.test/a:/b` is a web address's path.
    ["a drive path", /(?<![\w/.-])[A-Za-z]:(?:\\\\|\/)[^"]*/],
    ["a file: URL", /file:\/{2,3}(?:[A-Za-z](?::|%3A)|[^/"]+\/)[^"]*/i],
    ["a network share", /\\\\\\\\[^\\"\s]+\\\\[^"]*/],
    ["a URL-encoded drive path", /(?<![\w%])[A-Za-z]%3A(?:%5C|%2F|\/|\\\\)[^"]*/i],
  ];
  for (const [what, pattern] of paths) {
    const match = pattern.exec(text);
    if (match !== null) found.push(`${what} (${match[0].slice(0, 80)})`);
  }
  return found;
}

const PROFILE_VARS = ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "HOMEDRIVE", "HOMEPATH", "HOME"];

if (process.argv[1] !== undefined && resolve(process.argv[1]) === resolve(import.meta.filename)) {
  await runCheck(async () => {
    if (process.platform !== "win32") fail("report", "this checks the Windows build's reports and runs on Windows");
    requireThrowawayMachine("report");
    const [zipArg, version = ""] = process.argv.slice(2).filter((a) => !a.startsWith("--"));
    if (zipArg === undefined) fail("report", "usage: node scripts/windows/report-check.ts <ghost-tv-*-windows-x86_64.zip> [version]");
    const system32 = join(process.env["SystemRoot"] ?? "C:\\Windows", "System32");

    step("the update zip, unpacked where the setup installs, in an empty profile");
    const work = realpathSync(mkdtempSync(join(tmpdir(), "ghost-tv-report-")));
    const profile = join(work, "profile");
    const [roaming, local] = [join(profile, "AppData", "Roaming"), join(profile, "AppData", "Local")];
    const install = join(local, "Programs", "ghost-tv");
    for (const dir of [install, join(roaming, "ghost-tv"), join(local, "Temp"), join(work, "cwd")]) mkdirSync(dir, { recursive: true });
    const unpacked = run(join(system32, "tar.exe"), ["-xf", resolve(zipArg), "-C", install]);
    if (unpacked.status !== 0) fail("report", `couldn't unpack ${zipArg}: ${unpacked.stderr}`);
    const exe = join(install, "ghost-tv.exe");
    const record = debugRecordOf(exe);
    console.log(`ghost-tv.exe: debug ID ${record.debugId}, code ID ${record.codeId}, PDB named ${record.pdb}`);
    // The linker writes the PDB's path here; /PDBALTPATH:%_PDB% keeps the build machine's folders out.
    if (record.pdb !== "ghost_tv.pdb") fail("report", `ghost-tv.exe names its PDB '${record.pdb}', not 'ghost_tv.pdb': the build machine's path ships in it. Check build.ts's /PDBALTPATH.`);
    // A worker that ends at once (where.exe, given nothing to find), so the app has something to report.
    copyFileSync(join(system32, "where.exe"), join(install, "ghost-tv-youtube-worker.exe"));
    // Reports on; update checks and tool updates off, so nothing here reaches the network even in a
    // release run (a dry run's build has both off anyway).
    writeFileSync(join(roaming, "ghost-tv", "settings.json"), JSON.stringify({ error_reports: true, check_updates: false, update_tools: false }));

    step("a start with reports on, the DSN on a loopback stand-in");
    const envelopes: string[] = [];
    const server = createServer((request, response) => {
      let body = "";
      request.setEncoding("utf8");
      request.on("data", (chunk: string) => (body += chunk));
      request.on("end", () => {
        envelopes.push(body);
        response.writeHead(200, { "content-type": "application/json" }).end("{}");
      });
    });
    await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
    const { port } = Schema.decodeUnknownSync(Schema.Struct({ port: Schema.Number }))(server.address());
    const env: NodeJS.ProcessEnv = {};
    for (const [name, value] of Object.entries(process.env)) {
      if (PROFILE_VARS.includes(name.toUpperCase()) || /^(GHOST_TV_|SENTRY_|XDG_)/i.test(name)) continue;
      env[name] = value;
    }
    Object.assign(env, {
      USERPROFILE: profile, APPDATA: roaming, LOCALAPPDATA: local, TEMP: join(local, "Temp"), TMP: join(local, "Temp"),
      SENTRY_DSN_APP: `http://public@127.0.0.1:${port}/1`, NO_PROXY: "127.0.0.1", no_proxy: "127.0.0.1",
    });
    const app = spawn(exe, [], { env, cwd: join(work, "cwd"), stdio: ["ignore", "pipe", "pipe"] });
    let stderr = "";
    app.stderr.on("data", (chunk: Buffer) => (stderr += chunk.toString()));
    app.stdout.resume();
    let exited: number | null | undefined;
    const ended = new Promise<boolean>((done) => app.once("exit", (code) => ((exited = code), done(true))));
    // The image is read on a thread of its own once reports are on: an earlier event may lack it.
    const stopped = (): Sent[] => envelopes.flatMap(eventsIn).filter((each) => each.text.includes(WORKER_STOPPED));
    const reported = (): Sent | undefined => stopped().find((each) => imageOf(each.event, "ghost-tv.exe") !== undefined);
    let sent: Sent | undefined;
    try {
      for (const deadline = Date.now() + 60_000; sent === undefined && Date.now() < deadline; ) {
        const gone = await Promise.race([ended, new Promise<boolean>((done) => setTimeout(() => done(false), 500))]);
        sent = reported();
        if (gone) break;
      }
    } finally {
      if (exited === undefined) run("taskkill.exe", ["/PID", String(app.pid), "/T", "/F"]);
      server.close();
    }
    console.log(stderr.replace(/^/gm, "  stderr: "));
    if (sent === undefined && stopped().length > 0) {
      fail("report", `${stopped().length} report(s) of the stopped worker reached the stand-in in 60 s, none listing ghost-tv.exe's image: the app never read it, or never attached it (apps/desktop/src/telemetry/images.rs)`);
    }
    if (sent === undefined) {
      fail("report", `no report of the stopped worker reached the stand-in in 60 s (${exited === undefined ? "the app was still running" : `the app exited ${exited}`}; ${envelopes.length} envelopes). Is Settings' "Send crash and error reports" still read from settings.json's error_reports?`);
    }

    step("the report lists ghost-tv.exe with the PDB's debug ID, and no profile folder");
    const { event } = sent;
    if (version !== "" && event.release !== `ghost-tv@${version}`) fail("report", `the report's release is ${event.release ?? "none"}, not ghost-tv@${version}: the Sentry job uploads under that name`);
    const images = imagesOf(event);
    const image = imageOf(event, "ghost-tv.exe");
    console.log(`report: ${images.length} image listed: ${images.map((i) => i.codeFile).join(", ")}`);
    if (image === undefined) console.log(`the report's debug_meta: ${JSON.stringify(event.debug_meta ?? null)}`);
    if (image === undefined) fail("report", `the report lists no ghost-tv.exe image (${images.length} images: ${images.map((i) => i.codeFile).join(", ") || "none"}), so Sentry can't match its frames to any debug file. Check apps/desktop/src/telemetry/images.rs.`);
    console.log(JSON.stringify(image));
    if (image.debugId !== record.debugId) fail("report", `the report gives ghost-tv.exe the debug ID ${image.debugId ?? "none"}, but the exe's is ${record.debugId}`);
    if (image.codeId !== undefined && image.codeId.toLowerCase() !== record.codeId) fail("report", `the report gives ghost-tv.exe the code ID ${image.codeId}, but the exe's is ${record.codeId}`);
    if (image.debugFile !== record.pdb) fail("report", `the report names the PDB '${image.debugFile ?? "none"}', not '${record.pdb}'`);
    if (images.length !== 1) fail("report", `the report lists ${images.length} images; it must list ghost-tv.exe alone, so it says nothing about other software on the PC`);
    if (image.codeFile !== "ghost-tv.exe") fail("report", `the report names the program '${image.codeFile}', not 'ghost-tv.exe': its folder must not leave the PC`);
    // Every item of every envelope the app sent: events, sessions, logs, traces.
    const leaks = leaksIn(envelopes.join("\n"), [profile, work, homedir()], userInfo().username);
    if (leaks.length > 0) fail("report", `what the app sent still carries ${leaks.join("; ")}`);
    const base = image.imageAddr === undefined ? 0n : BigInt(image.imageAddr);
    if (base === 0n) fail("report", `the report gives ghost-tv.exe no load address (${image.imageAddr ?? "none"}): Sentry couldn't place a frame's address in it`);
    // The SDK sends where the code ends as the size (findshlibs' `len`): every frame's address is
    // below it. It must be that, and inside the loaded image.
    if (record.codeEnd === 0 || record.codeEnd > record.sizeOfImage) fail("report", `ghost-tv.exe's code ends at 0x${record.codeEnd.toString(16)}, outside its 0x${record.sizeOfImage.toString(16)}-byte image`);
    if (image.imageSize !== record.codeEnd) fail("report", `the report gives ghost-tv.exe a size of ${image.imageSize ?? "none"}, but its code ends at ${record.codeEnd} bytes from its load address: Sentry would place frames outside it`);
    const range = `${image.imageAddr ?? "none"} + 0x${record.codeEnd.toString(16)} (code; image 0x${record.sizeOfImage.toString(16)})`;
    console.log(`report: ghost-tv.exe image debug ID ${image.debugId}, code ID ${image.codeId ?? "none"}, debug file ${image.debugFile}, path ${image.codeFile}, loaded at ${range}`);
    summary(`Report from the shipped ghost-tv.exe: ${images.length} image, \`${image.codeFile}\`, debug ID \`${image.debugId}\`, loaded at \`${range}\``);
    const output = process.env["GITHUB_OUTPUT"];
    if (output !== undefined && output !== "") appendFileSync(output, `debug-id=${image.debugId}\n`);
  });
}
