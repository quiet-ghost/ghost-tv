import { createCipheriv, createHash, pbkdf2Sync } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterEach, beforeEach, describe, expect, it } from "@effect/vitest";
import type * as Cause from "effect/Cause";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Queue from "effect/Queue";
import * as Result from "effect/Result";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { CookieDatabaseDenied, CookieDatabaseUnreadable, type CookieSite } from "./browser-cookies.js";
import {
  AppBoundEncryption, BrowserSessions, CookieKeyUnavailable, CookiesUndecryptable, KeyringTimedOut, KeyringUnavailable, NoCookieDatabase, NoSecretTool,
  UnsupportedEncryption, importFailureMessage, type ImportSource,
} from "./browser-session.js";
import { Keyring, type KeyringAnswer } from "./chromium-keyring.js";
import { SIGN_IN_NO_COOKIE_KEY, WorkerRequests, signInFailureMessage, signInKeyMissing } from "./worker-dispatch.js";
import { WorkerLoop } from "./worker-loop.js";
import { parseWorkerRequest } from "./worker-protocol.js";
import { YouTubeCatalog } from "./youtube-catalog.js";

// Synthetic values only: none of these are real sessions.
const PEANUTS = pbkdf2Sync("peanuts", "saltysalt", 1, 16, "sha1");
const KEYRING_PASSWORD = "synthetic-keyring-password";
const V11 = pbkdf2Sync(KEYRING_PASSWORD, "saltysalt", 1, 16, "sha1");
const TOKEN = "abcdefghijklmnopqrstuvwxyz0123";

/** A Windows Chromium value: AES-256-GCM with the key from Local State (`v10`), or app-bound (`v20`). */
const WINDOWS_KEY = Buffer.from([...Array(32).keys()].map((i) => 0x40 + i));
const COOKIE_KEY = { kind: "aes256_gcm", key: WINDOWS_KEY.toString("hex") } as const;
function encryptGcm(prefix: "v10" | "v20", host: string, value: string): Uint8Array {
  const nonce = Buffer.alloc(12, 0x11);
  const cipher = createCipheriv("aes-256-gcm", WINDOWS_KEY, nonce);
  const plain = Buffer.concat([createHash("sha256").update(host).digest(), Buffer.from(value)]);
  return Buffer.concat([Buffer.from(prefix), nonce, cipher.update(plain), cipher.final(), cipher.getAuthTag()]);
}

/** A Windows Chromium cookie database (v24) at `<dir>/<sub>/Network/Cookies`. */
function windowsChromium(rows: [host: string, name: string, value: string, scheme: "v10" | "v20" | "plain"][], sub = "Default"): string {
  const dir = scratch("windows-chromium-profile-");
  mkdirSync(join(dir, sub, "Network"), { recursive: true });
  const db = new DatabaseSync(join(dir, sub, "Network", "Cookies"));
  db.exec("CREATE TABLE meta (key TEXT, value TEXT); INSERT INTO meta VALUES ('version', '24');");
  db.exec("CREATE TABLE cookies (creation_utc INTEGER, host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB)");
  const insert = db.prepare("INSERT INTO cookies VALUES (?, ?, ?, ?, ?)");
  rows.forEach(([host, name, value, scheme], i) => scheme === "plain"
    ? insert.run(i, host, name, value, new Uint8Array())
    : insert.run(i, host, name, "", encryptGcm(scheme, host, value)));
  db.close();
  return dir;
}

function encrypt(prefix: "v10" | "v11" | "v12", key: Buffer, host: string, value: string): Uint8Array {
  const cipher = createCipheriv("aes-128-cbc", key, Buffer.alloc(16, 0x20));
  const plain = Buffer.concat([createHash("sha256").update(host).digest(), Buffer.from(value)]);
  return Buffer.concat([Buffer.from(prefix), cipher.update(plain), cipher.final()]);
}

/** A profile folder that is absolute on this platform (never read). */
const PROFILE_DIR = join(tmpdir(), "u", "chromium", "Default");

const dirs: string[] = [];
function scratch(name: string): string {
  const dir = mkdtempSync(join(tmpdir(), name));
  dirs.push(dir);
  return dir;
}

type Row = [host: string, name: string, value: string, scheme?: "v10" | "v11" | "v12"];

/** A Chromium cookie database (v24) at `<dir>/<sub>/Cookies`. */
function chromium(rows: Row[], sub = "Default"): string {
  const dir = scratch("chromium-profile-");
  mkdirSync(join(dir, sub), { recursive: true });
  const db = new DatabaseSync(join(dir, sub, "Cookies"));
  db.exec("CREATE TABLE meta (key TEXT, value TEXT); INSERT INTO meta VALUES ('version', '24');");
  db.exec("CREATE TABLE cookies (creation_utc INTEGER, host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB)");
  const insert = db.prepare("INSERT INTO cookies VALUES (?, ?, ?, '', ?)");
  rows.forEach(([host, name, value, scheme = "v10"], i) =>
    insert.run(i, host, name, encrypt(scheme, scheme === "v10" ? PEANUTS : V11, host, value)));
  db.close();
  return dir;
}

function keyring(answers: Record<string, KeyringAnswer>, asked: string[] = []): Layer.Layer<Keyring> {
  return Layer.succeed(Keyring, Keyring.of({ lookup: (application) => Effect.sync(() => {
    asked.push(application);
    return answers[application] ?? { kind: "absent" };
  }) }));
}

/** The browser sessions over `lookup`, their private copies in this test's runtime folder. */
function sessions(lookup: Layer.Layer<Keyring> = keyring({})) {
  return BrowserSessions.layer.pipe(Layer.provide(lookup),
    Layer.provide(ConfigProvider.layer(ConfigProvider.fromEnv({ env: { XDG_RUNTIME_DIR: runtime } }))));
}

function readBrowserSession(userDataDir: string, site: CookieSite = "youtube", cookieKey?: ImportSource["cookieKey"]) {
  return Effect.flatMap(Effect.service(BrowserSessions), (browsers) => browsers.signInSession(userDataDir, site, cookieKey))
    .pipe(Effect.provide(sessions()));
}

function importBrowserSession(source: ImportSource, lookup: Layer.Layer<Keyring>, onKeyringPrompt: Effect.Effect<void> = Effect.void) {
  return Effect.flatMap(Effect.service(BrowserSessions), (browsers) => browsers.importSession(source, onKeyringPrompt))
    .pipe(Effect.provide(sessions(lookup)));
}

let runtime = "";
beforeEach(() => {
  runtime = scratch("runtime-");
});
afterEach(() => {
  // Every read's private copy is gone once it completes.
  expect(readdirSync(runtime)).toEqual([]);
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

describe("readBrowserSession (the throwaway sign-in profile)", () => {
  it.effect("returns the youtube.com cookies of a signed-in profile, decrypted, as a header", () => Effect.gen(function* () {
    const dir = chromium([
      [".youtube.com", "SAPISID", "abc/def"],
      [".youtube.com", "LOGIN_INFO", "AFmm:QUQ"],
      [".google.com", "SID", "not-youtube"],
      [".youtube.com", "PREF", "f6=40000000"],
    ]);
    expect(yield* readBrowserSession(dir)).toBe("SAPISID=abc/def; LOGIN_INFO=AFmm:QUQ; PREF=f6=40000000");
  }));

  it.effect("is null until the youtube.com session exists", () => Effect.gen(function* () {
    const dir = chromium([[".google.com", "SAPISID", "x"], [".youtube.com", "PREF", "y"]]);
    expect(yield* readBrowserSession(dir)).toBeNull();
  }));

  it.effect("is null for a profile with no cookie database yet", () => Effect.gen(function* () {
    expect(yield* readBrowserSession(scratch("browser-session-"))).toBeNull();
  }));

  it.effect("skips values whose host hash does not match", () => Effect.gen(function* () {
    const dir = chromium([[".youtube.com", "SAPISID", "a"], [".youtube.com", "LOGIN_INFO", "b"]]);
    const db = new DatabaseSync(join(dir, "Default", "Cookies"));
    db.prepare("UPDATE cookies SET encrypted_value = ? WHERE name = 'SAPISID'").run(encrypt("v10", PEANUTS, ".google.com", "a"));
    db.close();
    expect(yield* readBrowserSession(dir)).toBeNull();
  }));

  it.effect("finds Twitch's auth-token once twitch.tv has signed in", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "unique_id", "u"], [".twitch.tv", "auth-token", TOKEN]]);
    expect(yield* readBrowserSession(dir, "twitch")).toBe(TOKEN);
    expect(yield* readBrowserSession(chromium([[".twitch.tv", "unique_id", "u"]]), "twitch")).toBeNull();
  }));

  it.effect("refuses a Twitch token that isn't letters and digits (it becomes a config line)", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "auth-token", "abcdefghijklmnop\nqrst"]]);
    expect(yield* readBrowserSession(dir, "twitch")).toBeNull();
  }));
});

describe("importBrowserSession (a browser profile the person uses)", () => {
  it.effect("decrypts v11 values with the keyring entry that fits, asking only until one does", () => Effect.gen(function* () {
    const dir = chromium([
      [".youtube.com", "SAPISID", "s1", "v11"],
      [".youtube.com", "LOGIN_INFO", "l1", "v11"],
      // Other hosts are never selected: a value nothing can decrypt there changes nothing.
      [".google.com", "SID", "g", "v12"],
      ["example.com", "x", "y", "v12"],
    ]);
    const asked: string[] = [];
    const lookup = keyring({ chromium: { kind: "found", password: KEYRING_PASSWORD } }, asked);
    const session = yield* importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Default"), keyring: ["brave", "chromium", "helium"], site: "youtube" }, lookup);
    expect(session).toBe("SAPISID=s1; LOGIN_INFO=l1");
    expect(asked).toEqual(["brave", "chromium"]);
  }));

  it.effect("reads only Twitch's auth-token, from Network/Cookies, and never asks the keyring for v10", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "auth-token", TOKEN], [".twitch.tv", "persistent", "p", "v12"]], "Profile 1/Network");
    const asked: string[] = [];
    const session = yield* importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Profile 1"), keyring: ["chromium"], site: "twitch" }, keyring({}, asked));
    expect(session).toBe(TOKEN);
    expect(asked).toEqual([]);
  }));

  it.effect("says which keyring entries it tried when none decrypts", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "auth-token", TOKEN, "v11"]]);
    const failure = yield* Effect.flip(importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Default"), keyring: ["chrome", "vivaldi"], site: "twitch" },
      keyring({ chrome: { kind: "found", password: "wrong" } })));
    expect(failure).toBeInstanceOf(KeyringUnavailable);
    if (!(failure instanceof KeyringUnavailable)) return;
    expect(failure.labels).toEqual(["Chrome Safe Storage", "Vivaldi Safe Storage"]);
    const message = importFailureMessage(failure);
    expect(message).toContain("Chrome Safe Storage or Vivaldi Safe Storage");
    expect(message).not.toContain(TOKEN);
    expect(JSON.stringify(failure)).not.toContain(TOKEN);
  }));

  it.effect("doesn't say the keyring is waiting when it answers at once", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "auth-token", TOKEN, "v11"]]);
    const prompted: string[] = [];
    const fiber = yield* Effect.forkChild(importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Default"), keyring: ["chromium"], site: "twitch" },
      keyring({ chromium: { kind: "found", password: KEYRING_PASSWORD } }), Effect.sync(() => { prompted.push("prompt"); })));
    expect(yield* Fiber.join(fiber)).toBe(TOKEN);
    yield* TestClock.adjust("10 seconds");
    expect(prompted).toEqual([]);
  }));

  it.effect("says the keyring is waiting on its prompt, then gives up after a minute, importing nothing", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "auth-token", TOKEN, "v11"]]);
    const prompted: string[] = [];
    const stopped: string[] = [];
    const locked = Layer.succeed(Keyring, Keyring.of({ lookup: (application) =>
      Effect.onInterrupt(Effect.never, () => Effect.sync(() => { stopped.push(application); })) }));
    const fiber = yield* Effect.forkChild(Effect.flip(importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Default"), keyring: ["chromium", "helium"], site: "twitch" },
      locked, Effect.sync(() => { prompted.push("prompt"); }))));
    yield* TestClock.adjust("999 millis");
    expect(prompted).toEqual([]);
    yield* TestClock.adjust("1 millis");
    expect(prompted).toEqual(["prompt"]);
    yield* TestClock.adjust("58 seconds");
    expect(fiber.pollUnsafe()).toBeUndefined();
    yield* TestClock.adjust("1 second");
    const failure = yield* Fiber.join(fiber);
    expect(failure).toBeInstanceOf(KeyringTimedOut);
    if (!(failure instanceof KeyringTimedOut)) return;
    // The lookup waiting on the prompt was stopped (its secret-tool killed).
    expect(stopped).toEqual(["chromium"]);
    expect(prompted).toEqual(["prompt"]);
    expect(importFailureMessage(failure)).toBe("The system keyring didn't unlock within 60 seconds, so nothing was imported. "
      + "Unlock the keyring (answer its password prompt) and import again, or sign in in a new window instead.");
  }));

  it.effect("says secret-tool is missing when it can't ask the keyring at all", () => Effect.gen(function* () {
    const dir = chromium([[".twitch.tv", "auth-token", TOKEN, "v11"]]);
    const failure = yield* Effect.flip(importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Default"), keyring: ["chromium"], site: "twitch" },
      keyring({ chromium: { kind: "no_tool" } })));
    expect(failure).toBeInstanceOf(NoSecretTool);
  }));

  it.effect("is signed out (not an error) when the profile has no session for the site", () => Effect.gen(function* () {
    const dir = chromium([[".youtube.com", "PREF", "y"]]);
    expect(yield* importBrowserSession(
      { engine: "chromium", profileDir: join(dir, "Default"), keyring: [], site: "youtube" }, keyring({})))
      .toBeNull();
    expect(yield* Effect.flip(importBrowserSession(
      { engine: "chromium", profileDir: scratch("empty-profile-"), keyring: [], site: "youtube" }, keyring({}))))
      .toBeInstanceOf(NoCookieDatabase);
  }));

  it.effect("reads a Firefox profile's default-container cookies, including what's still in the WAL", () => Effect.gen(function* () {
    const dir = scratch("firefox-profile-");
    // The browser keeps the database open in WAL mode; the rows below are only in the WAL.
    const live = new DatabaseSync(join(dir, "cookies.sqlite"));
    live.exec("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;");
    live.exec("CREATE TABLE moz_cookies (id INTEGER PRIMARY KEY, originAttributes TEXT NOT NULL DEFAULT '', name TEXT, value TEXT, host TEXT, creationTime INTEGER)");
    const insert = live.prepare("INSERT INTO moz_cookies (originAttributes, name, value, host, creationTime) VALUES (?, ?, ?, ?, ?)");
    insert.run("", "SAPISID", "ff-s", ".youtube.com", 1);
    insert.run("", "LOGIN_INFO", "ff-l", ".youtube.com", 2);
    insert.run("^userContextId=2", "SAPISID", "other-container", ".youtube.com", 3);
    insert.run("", "SID", "google", ".google.com", 4);
    insert.run("", "auth-token", TOKEN, ".twitch.tv", 5);
    yield* Effect.gen(function* () {
      expect(yield* importBrowserSession({ engine: "firefox", profileDir: dir, keyring: [], site: "youtube" }, keyring({})))
        .toBe("SAPISID=ff-s; LOGIN_INFO=ff-l");
      expect(yield* importBrowserSession({ engine: "firefox", profileDir: dir, keyring: [], site: "twitch" }, keyring({})))
        .toBe(TOKEN);
    }).pipe(Effect.ensuring(Effect.sync(() => live.close())));
  }));

  it.effect("reports a database it can't read as a value, never its contents, and still deletes the copy", () => Effect.gen(function* () {
    const dir = scratch("broken-profile-");
    writeFileSync(join(dir, "cookies.sqlite"), "synthetic-not-a-database");
    const failure = yield* Effect.flip(importBrowserSession(
      { engine: "firefox", profileDir: dir, keyring: [], site: "youtube" }, keyring({})));
    expect(failure).toBeInstanceOf(CookieDatabaseUnreadable);
  }));
});

function windowsSource(dir: string, site: CookieSite, cookieKey: ImportSource["cookieKey"]): ImportSource {
  return { engine: "chromium", profileDir: join(dir, "Default"), keyring: ["chrome"], site, cookieKey };
}

describe("a Windows Chromium profile (the key read by the app from Local State)", () => {
  it.effect("decrypts v10 values with the key it was given, and never asks the keyring", () => Effect.gen(function* () {
    const dir = windowsChromium([
      [".youtube.com", "SAPISID", "w1", "v10"], [".youtube.com", "LOGIN_INFO", "w2", "v10"], [".youtube.com", "PREF", "p", "plain"],
    ]);
    const asked: string[] = [];
    expect(yield* importBrowserSession(windowsSource(dir, "youtube", COOKIE_KEY), keyring({}, asked))).toBe("SAPISID=w1; LOGIN_INFO=w2; PREF=p");
    expect(asked).toEqual([]);
    const twitch = windowsChromium([[".twitch.tv", "auth-token", TOKEN, "v10"]]);
    expect(yield* readBrowserSession(twitch, "twitch", COOKIE_KEY)).toBe(TOKEN);
  }));

  it.effect("refuses app-bound (v20) values with their own message, importing nothing", () => Effect.gen(function* () {
    // Even with a usable v10 session beside it: a session missing the app-bound cookies isn't the person's.
    const dir = windowsChromium([
      [".youtube.com", "SAPISID", "w1", "v10"], [".youtube.com", "LOGIN_INFO", "w2", "v10"], [".youtube.com", "__Secure-3PSID", "s", "v20"],
    ]);
    const failure = yield* Effect.flip(importBrowserSession(windowsSource(dir, "youtube", COOKIE_KEY), keyring({})));
    expect(failure).toBeInstanceOf(AppBoundEncryption);
    if (!(failure instanceof AppBoundEncryption)) return;
    expect(importFailureMessage(failure)).toBe("This browser protects its cookies from other apps (app-bound encryption), "
      + "so ghost-tv can't read them and nothing was imported. Sign in in a new window instead.");
    expect(yield* Effect.flip(readBrowserSession(dir, "youtube", COOKIE_KEY))).toBeInstanceOf(AppBoundEncryption);
  }));

  it.effect("says why the key couldn't be read when v10 values need it", () => Effect.gen(function* () {
    const dir = windowsChromium([[".twitch.tv", "auth-token", TOKEN, "v10"]]);
    const failure = yield* Effect.flip(importBrowserSession(
      windowsSource(dir, "twitch", { kind: "unavailable", reason: "unprotect_failed" }), keyring({})));
    expect(failure).toBeInstanceOf(CookieKeyUnavailable);
    if (!(failure instanceof CookieKeyUnavailable)) return;
    // Another account's profile: opening the browser again wouldn't help.
    expect(importFailureMessage(failure)).toBe("Windows can only unlock this browser profile's cookie key for the account that "
      + "created it, so nothing was imported. Sign in in a new window instead.");
    expect(importFailureMessage(new CookieKeyUnavailable({ reason: "no_local_state" })))
      .toContain("(the file is missing), so nothing was imported. Open the browser once, close it, and import again");
    expect(JSON.stringify(failure)).not.toContain(TOKEN);
    // Plain values need no key.
    const plain = windowsChromium([[".twitch.tv", "auth-token", TOKEN, "plain"]]);
    expect(yield* importBrowserSession(windowsSource(plain, "twitch", { kind: "unavailable", reason: "no_local_state" }), keyring({}))).toBe(TOKEN);
  }));

  it.effect("says the cookies couldn't be decrypted when the key is wrong, and when only unknown schemes are there", () => Effect.gen(function* () {
    const dir = windowsChromium([[".twitch.tv", "auth-token", TOKEN, "v10"]]);
    const wrong = { kind: "aes256_gcm", key: "00".repeat(32) } as const;
    const failure = yield* Effect.flip(importBrowserSession(windowsSource(dir, "twitch", wrong), keyring({})));
    expect(failure).toBeInstanceOf(CookiesUndecryptable);
    if (!(failure instanceof CookiesUndecryptable)) return;
    expect(importFailureMessage(failure)).toBe("The browser's cookies couldn't be decrypted with this profile's key, so nothing was imported. "
      + "Sign in in a new window instead.");
    // A value that authenticates but carries another host's hash is skipped, not an error.
    const moved = windowsChromium([[".twitch.tv", "auth-token", TOKEN, "v10"]]);
    const db = new DatabaseSync(join(moved, "Default", "Network", "Cookies"));
    db.prepare("UPDATE cookies SET host_key = 'twitch.tv'").run();
    db.close();
    expect(yield* importBrowserSession(windowsSource(moved, "twitch", COOKIE_KEY), keyring({}))).toBeNull();
    const linuxStyle = chromium([[".twitch.tv", "auth-token", TOKEN, "v11"]]);
    expect(yield* Effect.flip(importBrowserSession(windowsSource(linuxStyle, "twitch", COOKIE_KEY), keyring({}))))
      .toBeInstanceOf(UnsupportedEncryption);
  }));
});

describe("Windows replies in the worker", () => {
  const catalog = Layer.succeed(YouTubeCatalog, YouTubeCatalog.of({ execute: () => Effect.die("no catalog requests here") }));
  const handle = (line: string) => Effect.gen(function* () {
    const parsed = parseWorkerRequest(line);
    if (!Result.isSuccess(parsed) || parsed.success.method === "cancel") return yield* Effect.die("a valid request");
    const requests = yield* WorkerRequests;
    return yield* requests.handle(parsed.success, () => Effect.void);
  }).pipe(Effect.provide(WorkerRequests.layer.pipe(Layer.provide(Layer.mergeAll(catalog, sessions())))));

  it.effect("tells the import dialog and the sign-in window about app-bound cookies in their own words", () => Effect.gen(function* () {
    const dir = windowsChromium([[".twitch.tv", "auth-token", TOKEN, "v20"]]);
    const imported = yield* handle(JSON.stringify({ id: "1", method: "browser_import", engine: "chromium", profile_dir: join(dir, "Default"),
      keyring: [], site: "twitch", cookie_key: COOKIE_KEY }));
    expect(imported).toEqual({ id: "1", ok: false, error: { code: "browser_unreadable", message: "This browser protects its cookies "
      + "from other apps (app-bound encryption), so ghost-tv can't read them and nothing was imported. Sign in in a new window instead." } });
    const signIn = yield* handle(JSON.stringify({ id: "2", method: "browser_session", profile_dir: dir, site: "twitch", cookie_key: COOKIE_KEY }));
    expect(signIn).toMatchObject({ id: "2", ok: false, error: { code: "provider_unavailable" } });
    expect(JSON.stringify(signIn)).toContain("set GHOST_TV_BROWSER to another Chromium-based browser");
    expect(JSON.stringify([imported, signIn])).not.toContain(TOKEN);
  }));

  it.effect("tells the sign-in window its cookies couldn't be decrypted, without the key or the cookie", () => Effect.gen(function* () {
    const dir = windowsChromium([[".youtube.com", "SAPISID", TOKEN, "v10"]]);
    const wrong = { kind: "aes256_gcm", key: "ab".repeat(32) } as const;
    const signIn = yield* handle(JSON.stringify({ id: "3", method: "browser_session", profile_dir: dir, site: "youtube", cookie_key: wrong }));
    expect(signIn).toEqual({ id: "3", ok: false, error: { code: "provider_unavailable", message: signInFailureMessage(new CookiesUndecryptable()) } });
    expect(JSON.stringify(signIn)).not.toContain(TOKEN);
    expect(JSON.stringify(signIn)).not.toContain("abab");
  }));

  it("words the sign-in window's denied database and missing key as the import dialog does, naming no value", () => {
    const denied = signInFailureMessage(new CookieDatabaseDenied({ file: "Cookies" }));
    expect(denied).toContain("isn't allowed to read the sign-in browser's cookie database (Cookies)");
    expect(denied).toContain("nothing was saved");
    expect(signInFailureMessage(new CookiesUndecryptable())).toContain("couldn't be decrypted");
    for (const message of [denied, signInFailureMessage(new CookiesUndecryptable()), SIGN_IN_NO_COOKIE_KEY]) {
      expect(message).toContain("import from a browser you're already signed in to instead");
      expect(message).not.toContain(TOKEN);
      expect(message).not.toContain(WINDOWS_KEY.toString("hex"));
    }
    // Only Windows needs the app's key; Linux reads the sign-in profile with Chromium's fixed one.
    expect(signInKeyMissing("win32", undefined)).toBe(true);
    expect(signInKeyMissing("win32", COOKIE_KEY)).toBe(false);
    expect(signInKeyMissing("linux", undefined)).toBe(false);
  });
});

describe("browser_import requests", () => {
  const windows = process.platform === "win32";
  const request = { id: "4", method: "browser_import", engine: "chromium", profile_dir: PROFILE_DIR, keyring: ["chromium"], site: "twitch" };

  it("parses a profile import", () => {
    expect(Result.isSuccess(parseWorkerRequest(JSON.stringify(request)))).toBe(true);
    const session = parseWorkerRequest(JSON.stringify({ id: "5", method: "browser_session", profile_dir: join(tmpdir(), "x") }));
    expect(Result.isSuccess(session) && session.success.method === "browser_session" && session.success.site).toBe("youtube");
  });

  // Absolute is per platform: `C:/x` is a relative path on Linux, `/x` a drive-relative one on Windows.
  const windowsPaths = ["C:\\Users\\u\\AppData\\Local\\Google\\Chrome\\User Data\\Default", "C:/Users/u/Default",
    "\\\\server\\share\\Default", "\\\\?\\C:\\Users\\u\\Default"];
  const unixPaths = ["/x", "/home/u/.config/chromium/Default"];

  it("takes this platform's absolute profile folders, and the app's cookie key", () => {
    for (const profile_dir of windows ? windowsPaths : unixPaths) {
      expect(Result.isSuccess(parseWorkerRequest(JSON.stringify({ ...request, profile_dir, cookie_key: COOKIE_KEY }))), profile_dir).toBe(true);
    }
    for (const profile_dir of windows ? unixPaths : windowsPaths) {
      expect(Result.isFailure(parseWorkerRequest(JSON.stringify({ ...request, profile_dir }))), profile_dir).toBe(true);
    }
    const parsed = parseWorkerRequest(JSON.stringify({ ...request, cookie_key: { kind: "unavailable", reason: "no_key" } }));
    expect(Result.isSuccess(parsed) && parsed.success.method === "browser_import" && parsed.success.cookie_key)
      .toEqual({ kind: "unavailable", reason: "no_key" });
    const session = parseWorkerRequest(JSON.stringify({ id: "6", method: "browser_session", profile_dir: join(tmpdir(), "signin"), cookie_key: COOKIE_KEY }));
    expect(Result.isSuccess(session)).toBe(true);
  });

  it("refuses relative paths, odd keyring names and unknown sites", () => {
    for (const bad of [
      { ...request, profile_dir: "relative/Default" },
      { ...request, profile_dir: "x" },
      { ...request, profile_dir: ".\\x" },
      { ...request, profile_dir: "..\\x" },
      { ...request, profile_dir: "C:x" },
      { ...request, profile_dir: "\\x" },
      { ...request, cookie_key: { kind: "aes256_gcm", key: "short" } },
      { ...request, cookie_key: { kind: "unavailable", reason: "something else" } },
      { ...request, keyring: ["chromium; rm -rf"] },
      { ...request, site: "google" },
      { ...request, engine: "safari" },
    ]) {
      expect(Result.isFailure(parseWorkerRequest(JSON.stringify(bad)))).toBe(true);
    }
  });
});

describe("a browser import in the worker loop", () => {
  it.effect("keeps answering catalog requests while the keyring's prompt is up, then times out with a clear reply", () => Effect.gen(function* () {
    const dir = chromium([[".youtube.com", "SAPISID", "s1", "v11"], [".youtube.com", "LOGIN_INFO", "l1", "v11"]]);
    const locked = Layer.succeed(Keyring, Keyring.of({ lookup: () => Effect.never }));
    const catalog = Layer.succeed(YouTubeCatalog, YouTubeCatalog.of({ execute: (request) =>
      Effect.succeed({ outcome: Result.succeed({ kind: "search_suggestions", query: request.method === "search_suggestions" ? request.query : "", suggestions: ["lofi beats"] }) }) }));
    const worker = WorkerRequests.layer.pipe(Layer.provide(Layer.mergeAll(catalog, sessions(locked))));
    const input = yield* Queue.unbounded<string, Cause.Done>();
    const output = yield* Queue.unbounded<string>();
    const loop = yield* Effect.forkChild(WorkerLoop.run(Stream.fromQueue(input), (line) => Queue.offer(output, line).pipe(Effect.asVoid))
      .pipe(Effect.provide(worker)));
    const next = Effect.map(Queue.take(output), (line) => JSON.parse(line));

    yield* Queue.offer(input, JSON.stringify({ id: "1", method: "browser_import", engine: "chromium", profile_dir: join(dir, "Default"), keyring: ["chromium"], site: "youtube" }));
    yield* Queue.offer(input, JSON.stringify({ id: "2", method: "search_suggestions", query: "lofi" }));
    expect(yield* next).toEqual({ id: "2", ok: true, result: { kind: "search_suggestions", query: "lofi", suggestions: ["lofi beats"] } });
    yield* TestClock.adjust("1 second");
    expect(yield* next).toEqual({ id: "1", ok: true, result: { kind: "keyring_prompt" } });
    yield* Queue.offer(input, JSON.stringify({ id: "3", method: "search_suggestions", query: "jazz" }));
    expect(yield* next).toMatchObject({ id: "3", ok: true });
    yield* TestClock.adjust("59 seconds");
    const reply = yield* next;
    expect(reply).toMatchObject({ id: "1", ok: false, error: { code: "browser_unreadable" } });
    expect(reply.error.message).toContain("didn't unlock within 60 seconds, so nothing was imported");
    yield* Queue.end(input);
    yield* Fiber.join(loop);
  }));
});
