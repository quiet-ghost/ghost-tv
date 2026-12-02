import { execFile } from "node:child_process";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

/**
 * Chromium's cookie key on Linux, from the Secret Service: the password Chromium keeps as
 * "<Name> Safe Storage" (schema `chrome_libsecret_os_crypt_password_v2`, attribute `application`),
 * read with libsecret's `secret-tool`, which also shows the keyring's unlock prompt when it's
 * locked. The password is a secret: it stays in this process and is never logged.
 */
export type KeyringAnswer =
  | { kind: "found"; password: string }
  | { kind: "absent" }
  /** `secret-tool` isn't installed. */
  | { kind: "no_tool" };

/**
 * One `command` lookup. It waits as long as the keyring's prompt does: the caller bounds it
 * (`BrowserSessions`), and interrupting it kills the process and waits for it to exit.
 */
function secretTool(command: string, args: string[]): Effect.Effect<KeyringAnswer> {
  return Effect.callback<KeyringAnswer>((resume) => {
    const child = execFile(command, args, { encoding: "utf8", maxBuffer: 4096 }, (error, stdout) => {
      if (error !== null && "code" in error && error.code === "ENOENT") return resume(Effect.succeed({ kind: "no_tool" }));
      const password = stdout.replace(/\n$/, "");
      resume(Effect.succeed(error === null && password !== "" ? { kind: "found", password } : { kind: "absent" }));
    });
    return Effect.callback<void>((exited) => {
      if (child.exitCode !== null || child.signalCode !== null) return exited(Effect.void);
      child.once("exit", () => exited(Effect.void));
      child.once("error", () => exited(Effect.void));
      if (!child.kill()) exited(Effect.void);
    });
  });
}

/** The keyring through `command` (`secret-tool`, or a stand-in in tests). */
function keyringWith(command: string) {
  return Keyring.of({
    lookup: Effect.fn("Keyring.lookup")(function* (application: string) {
      const v2 = yield* secretTool(command, ["lookup", "xdg:schema", "chrome_libsecret_os_crypt_password_v2", "application", application]);
      return v2.kind === "absent" ? yield* secretTool(command, ["lookup", "application", application]) : v2;
    }),
  });
}

/** The system keyring's Chromium "Safe Storage" entries. */
export class Keyring extends Context.Service<Keyring, {
  /**
   * The entry for `application` (v2 schema first, then any schema). Waits while the keyring's
   * unlock prompt is up; interrupting it stops the lookup's process.
   */
  readonly lookup: (application: string) => Effect.Effect<KeyringAnswer>;
}>()("ghost-tv/worker/Keyring") {
  static readonly layer = Layer.sync(Keyring, () => keyringWith("secret-tool"));

  /** Lookups through another `secret-tool`-compatible command. */
  static layerWith(command: string): Layer.Layer<Keyring> {
    return Layer.sync(Keyring, () => keyringWith(command));
  }
}

/** "chromium" → "Chromium Safe Storage", the entry's label as keyring managers show it. */
export function safeStorageLabel(application: string): string {
  return `${application.charAt(0).toUpperCase()}${application.slice(1)} Safe Storage`;
}
