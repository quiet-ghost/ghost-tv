import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import { Keyring } from "./chromium-keyring.js";

// Stand-ins for secret-tool: the system keyring is never asked.
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

/** An executable shell script `body`, in a fresh folder; returns its path and the folder. */
function script(body: (dir: string) => string) {
  const dir = mkdtempSync(join(tmpdir(), "fake-secret-tool-"));
  dirs.push(dir);
  const command = join(dir, "secret-tool");
  writeFileSync(command, `#!/bin/sh\n${body(dir)}\n`);
  chmodSync(command, 0o700);
  return { command, dir };
}

function lookup(command: string, application: string) {
  return Effect.flatMap(Effect.service(Keyring), (keyring) => keyring.lookup(application)).pipe(Effect.provide(Keyring.layerWith(command)));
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
    const { command } = script(() => `[ "$3" = chrome_libsecret_os_crypt_password_v2 ] && [ "$5" = chromium ] && printf 'synthetic-password\\n'`);
    expect(yield* lookup(command, "chromium")).toEqual({ kind: "found", password: "synthetic-password" });
    expect(yield* lookup(command, "brave")).toEqual({ kind: "absent" });
    expect(yield* lookup(join(tmpdir(), "no-such-secret-tool-here"), "chromium")).toEqual({ kind: "no_tool" });
  }));

  it.live("stops the secret-tool process waiting on the unlock prompt when the lookup is interrupted", () => Effect.gen(function* () {
    // Waits as secret-tool does while the keyring's prompt is up.
    const { command, dir } = script((d) => `echo $$ > '${d}/pid'\nexec sleep 30`);
    const pidFile = join(dir, "pid");
    const fiber = yield* Effect.forkChild(lookup(command, "chromium"));
    while (!existsSync(pidFile) || readFileSync(pidFile, "utf8").trim() === "") yield* Effect.sleep("10 millis");
    const pid = Number(readFileSync(pidFile, "utf8"));
    expect(running(pid)).toBe(true);
    yield* Fiber.interrupt(fiber);
    // Interrupting returns once the process has exited.
    expect(running(pid)).toBe(false);
  }));
});
