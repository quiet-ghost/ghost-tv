/**
 * What the two update checks share: the versions of the two builds they update between, the keys a
 * version's builds are made with, the edit that makes the app's crate the second version, and the
 * profile an update must leave as it was.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { devVersion, parseDevVersion } from "../dev-channel/version.ts";

/** A failed step: thrown, so the manifest and lock edits are always put back. */
export class BuildFailure extends Error {}

export function workspaceVersion(root: string): string {
  const version = /\[workspace\.package\][^[]*?\nversion = "([^"]+)"/.exec(readFileSync(join(root, "Cargo.toml"), "utf8"))?.[1];
  if (version === undefined) throw new BuildFailure("no version in Cargo.toml's [workspace.package]");
  return version;
}

/**
 * The version the second build is made at. For a development build it is the next power of ten: a
 * higher number that text order often puts first (100 before 35), so updating to it also shows the
 * numbers are compared as numbers.
 */
export function nextVersion(a: string): string {
  const dev = parseDevVersion(a);
  if (dev) {
    let next = 10;
    while (next <= dev.number) next *= 10;
    return devVersion(next, false);
  }
  const [major = 0, minor = 0, patch = 0] = (a.split("-")[0] ?? "").split(".").map(Number);
  return `${major}.${minor}.${patch + 1}`;
}

/** The compile-time variables holding the public keys of `version`'s channel. */
export function publicKeyVariables(version: string): readonly [string, string] {
  return parseDevVersion(version)
    ? ["GHOST_TV_DEV_PUBKEY", "GHOST_TV_DEV_PUBKEY_SPARE"]
    : ["GHOST_TV_UPDATE_PUBKEY", "GHOST_TV_UPDATE_PUBKEY_SPARE"];
}

/**
 * `env` as a test build of `version` is made: the throwaway key as its channel's keys and no build
 * channel, which would keep its updater off. A development build also gets no Sentry DSN.
 */
export function testBuildEnv(env: NodeJS.ProcessEnv, version: string, publicKey: string): NodeJS.ProcessEnv {
  const built = { ...env };
  delete built["GHOST_TV_CHANNEL"];
  if (parseDevVersion(version)) {
    for (const name of ["GHOST_TV_UPDATE_PUBKEY", "GHOST_TV_UPDATE_PUBKEY_SPARE", "GHOST_TV_SENTRY_DSN_APP", "GHOST_TV_SENTRY_DSN_WORKER"]) delete built[name];
  }
  for (const name of publicKeyVariables(version)) built[name] = publicKey;
  return built;
}

/**
 * Runs `body` with only the app's crate at version `to`, so only it compiles again:
 * apps/desktop/Cargo.toml and its Cargo.lock entry are edited, and put back however this ends.
 */
export function withAppVersion(root: string, from: string, to: string, body: () => void): void {
  /** The edited files as they were. */
  const edited = new Map<string, string>();
  const restore = (): void => {
    for (const [file, text] of edited) writeFileSync(file, text);
    edited.clear();
  };
  const stop = (): void => {
    restore();
    process.exit(1);
  };
  const edit = (file: string, was: string, now: string): void => {
    const text = readFileSync(file, "utf8");
    if (text.split(was).length !== 2) throw new BuildFailure(`${file} should hold '${was.replaceAll("\n", "\\n")}' once`);
    edited.set(file, text);
    writeFileSync(file, text.replace(was, now));
  };
  process.on("SIGINT", stop).on("SIGTERM", stop);
  try {
    edit(join(root, "apps", "desktop", "Cargo.toml"), "\nversion.workspace = true\n", `\nversion = "${to}"\n`);
    edit(join(root, "Cargo.lock"), `name = "ghost-tv"\nversion = "${from}"\n`, `name = "ghost-tv"\nversion = "${to}"\n`);
    body();
  } finally {
    restore();
    process.off("SIGINT", stop).off("SIGTERM", stop);
  }
}

type Json = boolean | number | string | null | Json[] | { [key: string]: Json };

/** Settings away from their defaults, which an update must keep. */
const SETTINGS = {
  theme: "nord", appearance: "light", volume: 37, muted: true, quality: "p720", theater: true, sidebar_rail: true,
  account_on_bot_check: false, mini_corner: "top_left", mini_fps: "30", check_updates: true, update_tools: false,
};

const STATE = {
  "queue.json": [{ video_id: "dQw4w9WgXcQ", title: "Queued before the update", author: "ghost-tv", duration: "3:32", thumbnail_url: null, metadata: "1 view", channel_id: null }],
  "searches.json": ["ghost-tv update check", "lofi"],
  "recent.json": [{ at: 1_700_000_000_000, what: { kind: "search", query: "lofi" } }],
} satisfies Json;

export interface Profile {
  /** The app's config folder (settings.json). */
  readonly config: string;
  /** The app's state folder (the queue, searches and recent visits). */
  readonly state: string;
}

/**
 * The files of a profile with choices of its own, and where each goes. A stable build only downloads
 * by itself with `auto_update` on; a development build must with it off.
 */
function profileFiles(profile: Profile, version: string): [string, Json][] {
  return [
    [join(profile.config, "settings.json"), { ...SETTINGS, auto_update: !parseDevVersion(version) }],
    ...Object.entries(STATE).map(([name, value]): [string, Json] => [join(profile.state, name), value]),
  ];
}

export function seedProfile(profile: Profile, version: string): void {
  mkdirSync(profile.config, { recursive: true });
  mkdirSync(profile.state, { recursive: true });
  for (const [file, value] of profileFiles(profile, version)) writeFileSync(file, JSON.stringify(value));
}

/** Whether everything in `seeded` is still in `now`; the app may have added fields. */
function kept(seeded: Json, now: Json | undefined): boolean {
  if (Array.isArray(seeded)) return Array.isArray(now) && now.length === seeded.length && seeded.every((item, i) => kept(item, now[i]));
  if (seeded instanceof Object) return now instanceof Object && !Array.isArray(now) && Object.entries(seeded).every(([key, value]) => kept(value, now[key]));
  return seeded === now || (seeded === null && now === undefined);
}

/** What an update lost or changed of the profile `seedProfile` made; empty when nothing. */
export function profileChanges(profile: Profile, version: string): string[] {
  return profileFiles(profile, version).flatMap(([file, seeded]) => {
    let text: string;
    try {
      text = readFileSync(file, "utf8");
    } catch {
      return [`${file} is gone`];
    }
    const now: Json = JSON.parse(text);
    return kept(seeded, now) ? [] : [`${file} was ${JSON.stringify(seeded)} and is ${text}`];
  });
}
