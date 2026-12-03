import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import { Keyring } from "./chromium-keyring.js";

// Stand-ins for secret-tool, as Node scripts so they run on every platform: the system keyring
// is never asked.
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** A Node script `body` (its arguments in `args`), in a fresh folder; returns its path and the folder. */
function script(body: (dir: string) => string) {
  const dir = mkdtempSync(join(tmpdir(), "fake-secret-tool-"));
  dirs.push(dir);
  const path = join(dir, "secret-tool.mjs");
  writeFileSync(path, `const args = process.argv.slice(2);\n${body(dir)}\n`);
  return { path, dir };
}

function lookup(path: string, application: string) {
  return Effect.flatMap(Effect.service(Keyring), (keyring) => keyring.lookup(application))
    .pipe(Effect.provide(Keyring.layerWith(process.execPath, [path])));
}

function running(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

describe("the keyring through secret-tool", () => {
  it.effect("reads the password it prints, and says when the tool isn't there", () => Effect.gen(function* () {
    const { path } = script(() => `if (args[2] === "chrome_libsecret_os_crypt_password_v2" && args[4] === "chromium") `
      + `process.stdout.write("synthetic-password\\n"); else process.exitCode = 1;`);
    expect(yield* lookup(path, "chromium")).toEqual({ kind: "found", password: "synthetic-password" });
    expect(yield* lookup(path, "brave")).toEqual({ kind: "absent" });
    const missing = Effect.flatMap(Effect.service(Keyring), (keyring) => keyring.lookup("chromium"))
      .pipe(Effect.provide(Keyring.layerWith(join(tmpdir(), "no-such-secret-tool-here"))));
    expect(yield* missing).toEqual({ kind: "no_tool" });
  }));

  it.live("stops the secret-tool process waiting on the unlock prompt when the lookup is interrupted", () => Effect.gen(function* () {
    // Waits as secret-tool does while the keyring's prompt is up.
    const { path, dir } = script((d) => `import { writeFileSync } from "node:fs";\nwriteFileSync(${JSON.stringify(join(d, "pid"))}, String(process.pid));\n`
      + "setTimeout(() => {}, 30_000);");
    const pidFile = join(dir, "pid");
    const fiber = yield* Effect.forkChild(lookup(path, "chromium"));
    while (!existsSync(pidFile) || readFileSync(pidFile, "utf8").trim() === "") yield* Effect.sleep("10 millis");
    const pid = Number(readFileSync(pidFile, "utf8"));
    expect(running(pid)).toBe(true);
    yield* Fiber.interrupt(fiber);
    // Interrupting returns once the process has exited.
    expect(running(pid)).toBe(false);
  }));
});
