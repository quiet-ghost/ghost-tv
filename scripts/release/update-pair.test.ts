import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { nextVersion, profileChanges, publicKeyVariables, seedProfile, testBuildEnv, withAppVersion } from "./update-pair.ts";

test("a stable version's second build is the next patch", () => {
  assert.equal(nextVersion("0.1.0"), "0.1.1");
  assert.equal(nextVersion("1.2.9"), "1.2.10");
  assert.equal(nextVersion("0.0.0-test.3"), "0.0.1");
});

test("a development version's second build is the next power of ten, which text order puts first", () => {
  assert.equal(nextVersion("0.0.0-dev-1"), "0.0.0-dev-10");
  assert.equal(nextVersion("0.0.0-dev-9"), "0.0.0-dev-10");
  assert.equal(nextVersion("0.0.0-dev-10"), "0.0.0-dev-100");
  assert.equal(nextVersion("0.0.0-dev-34"), "0.0.0-dev-100");
  assert.equal(nextVersion("0.0.0-dev-35-test"), "0.0.0-dev-100");
  assert.deepEqual(["0.0.0-dev-34", nextVersion("0.0.0-dev-34")].toSorted(), ["0.0.0-dev-100", "0.0.0-dev-34"]);
});

test("each channel's builds take its own keys", () => {
  assert.deepEqual(publicKeyVariables("0.1.0"), ["GHOST_TV_UPDATE_PUBKEY", "GHOST_TV_UPDATE_PUBKEY_SPARE"]);
  assert.deepEqual(publicKeyVariables("0.0.0-dev-35-test"), ["GHOST_TV_DEV_PUBKEY", "GHOST_TV_DEV_PUBKEY_SPARE"]);
  const env = { GHOST_TV_CHANNEL: "dry-run", GHOST_TV_UPDATE_PUBKEY: "real", GHOST_TV_SENTRY_DSN_APP: "dsn", PATH: "/bin" };
  assert.deepEqual(testBuildEnv(env, "0.0.0-dev-34", "test"), { PATH: "/bin", GHOST_TV_DEV_PUBKEY: "test", GHOST_TV_DEV_PUBKEY_SPARE: "test" });
  assert.deepEqual(testBuildEnv(env, "0.1.0", "test"), { PATH: "/bin", GHOST_TV_SENTRY_DSN_APP: "dsn", GHOST_TV_UPDATE_PUBKEY: "test", GHOST_TV_UPDATE_PUBKEY_SPARE: "test" });
  assert.equal(env.GHOST_TV_CHANNEL, "dry-run", "the caller's environment is left alone");
});

const manifest = '[package]\nname = "ghost-tv"\nversion.workspace = true\n';
const lock = '[[package]]\nname = "ghost-tv"\nversion = "0.0.0-dev-34"\n\n[[package]]\nname = "ghost-update"\nversion = "0.0.0-dev-34"\n';

/** A repository with just the two files the edit touches. */
function repository() {
  const root = mkdtempSync(join(tmpdir(), "update-pair-test-"));
  mkdirSync(join(root, "apps", "desktop"), { recursive: true });
  writeFileSync(join(root, "apps", "desktop", "Cargo.toml"), manifest);
  writeFileSync(join(root, "Cargo.lock"), lock);
  const read = () => [readFileSync(join(root, "apps", "desktop", "Cargo.toml"), "utf8"), readFileSync(join(root, "Cargo.lock"), "utf8")] as const;
  return { root, read };
}

test("only the app's crate gets the second version, and only while building it", () => {
  const { root, read } = repository();
  let during: readonly string[] = [];
  withAppVersion(root, "0.0.0-dev-34", "0.0.0-dev-100", () => {
    during = read();
  });
  assert.deepEqual(during, [manifest.replace("version.workspace = true", 'version = "0.0.0-dev-100"'), lock.replace("dev-34", "dev-100")]);
  assert.deepEqual(read(), [manifest, lock]);
  rmSync(root, { recursive: true });
});

test("the files are put back when the build fails, or the lock isn't at the first version", () => {
  const { root, read } = repository();
  assert.throws(() => withAppVersion(root, "0.0.0-dev-34", "0.0.0-dev-100", () => {
    throw new Error("cargo failed");
  }), /cargo failed/);
  assert.deepEqual(read(), [manifest, lock]);
  let ran = false;
  assert.throws(() => withAppVersion(root, "0.0.0-dev-33", "0.0.0-dev-100", () => {
    ran = true;
  }), /Cargo\.lock should hold/);
  assert.equal(ran, false);
  assert.deepEqual(read(), [manifest, lock]);
  rmSync(root, { recursive: true });
});

test("a seeded profile may gain fields, but loses and changes none", () => {
  const dir = mkdtempSync(join(tmpdir(), "update-pair-test-"));
  const profile = { config: join(dir, "config"), state: join(dir, "state") };
  seedProfile(profile, "0.0.0-dev-34");
  assert.deepEqual(profileChanges(profile, "0.0.0-dev-34"), []);
  const file = join(profile.config, "settings.json");
  const settings: Record<"theme" | "volume" | "auto_update", boolean | number | string> = JSON.parse(readFileSync(file, "utf8"));
  assert.equal(settings.auto_update, false, "a development build downloads whatever the stable setting says");
  writeFileSync(file, JSON.stringify({ ...settings, auto_update_dev: true }));
  assert.deepEqual(profileChanges(profile, "0.0.0-dev-34"), []);
  writeFileSync(file, JSON.stringify({ ...settings, volume: 100 }));
  assert.match(profileChanges(profile, "0.0.0-dev-34").join(), /settings\.json was/);
  writeFileSync(file, JSON.stringify(settings));
  writeFileSync(join(profile.state, "queue.json"), "[]");
  assert.match(profileChanges(profile, "0.0.0-dev-34").join(), /queue\.json was/);
  rmSync(join(profile.state, "recent.json"));
  assert.match(profileChanges(profile, "0.0.0-dev-34").join(), /recent\.json is gone/);
  rmSync(dir, { recursive: true });
});
