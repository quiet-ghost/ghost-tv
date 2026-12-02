import { expect, it } from "bun:test";
import { mkdtemp, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  readServiceRegistration,
  removeServiceRegistration,
  writeServiceRegistration,
} from "./service-registration";

const registration = {
  version: 1 as const,
  pid: 4242,
  origin: "http://127.0.0.1:3090",
  secret: "c".repeat(64),
};

async function withDirectory(work: (directory: string) => Promise<void>) {
  const directory = await mkdtemp(join(tmpdir(), "ghost-stream-registration-"));
  try {
    await work(directory);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

it("writes a private registration the desktop client can read back", () =>
  withDirectory(async (directory) => {
    const file = join(directory, "nested", "service.json");
    expect((await writeServiceRegistration(file, registration)).ok).toBe(true);
    if (process.platform !== "win32") expect((await stat(file)).mode & 0o777).toBe(0o600);
    expect(await readServiceRegistration(file)).toEqual({ ok: true, value: registration });
  }));

it("removes only its own registration, leaving a newer instance's file in place", () =>
  withDirectory(async (directory) => {
    const file = join(directory, "service.json");
    await writeServiceRegistration(file, { ...registration, pid: 9999 });
    await removeServiceRegistration(file, 4242);
    expect((await readServiceRegistration(file)).ok).toBe(true);
    await removeServiceRegistration(file, 9999);
    expect(await readServiceRegistration(file)).toMatchObject({
      ok: false,
      error: { code: "not_found" },
    });
  }));
