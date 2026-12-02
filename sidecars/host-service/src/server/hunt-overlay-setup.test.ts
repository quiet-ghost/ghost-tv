import { expect, it } from "bun:test";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { writeHuntOverlayEnvironment } from "./hunt-overlay-setup";

it("prepares a private overlay environment without returning its key or replacing an existing file", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rainbet-overlay-setup-"));
  const filename = join(directory, "data", "hunt-overlay.env");
  const input = {
    HUNT_OVERLAY_PUBLIC_ORIGIN: "https://overlay.example",
    HUNT_OVERLAY_PORT: "3001",
    HUNT_OVERLAY_KEY: "ab".repeat(32),
  };
  try {
    const result = await writeHuntOverlayEnvironment(filename, input);
    expect(result).toEqual({
      ok: true,
      value: { filename, publicOrigin: "https://overlay.example", port: 3001 },
    });
    expect(JSON.stringify(result)).not.toContain(input.HUNT_OVERLAY_KEY);
    const content = await readFile(filename, "utf8");
    expect(content).toBe(
      `HUNT_OVERLAY_PUBLIC_ORIGIN=https://overlay.example\nHUNT_OVERLAY_PORT=3001\nHUNT_OVERLAY_KEY=${input.HUNT_OVERLAY_KEY}\n`,
    );
    expect((await stat(filename)).mode & 0o777).toBe(0o600);
    const repeated = await writeHuntOverlayEnvironment(filename, {
      ...input,
      HUNT_OVERLAY_KEY: "cd".repeat(32),
    });
    expect(repeated).toMatchObject({ ok: false, error: { code: "overlay_conflict" } });
    expect(await readFile(filename, "utf8")).toBe(content);
  } finally {
    await rm(directory, { recursive: true });
  }
});

it("rejects incomplete or unsafe source settings before writing an environment file", async () => {
  const directory = await mkdtemp(join(tmpdir(), "rainbet-overlay-setup-"));
  const filename = join(directory, "source.env");
  try {
    for (const publicOrigin of [
      "http://overlay.example",
      "https://overlay.example/path",
      "invalid",
    ])
      expect(
        (
          await writeHuntOverlayEnvironment(filename, {
            HUNT_OVERLAY_PUBLIC_ORIGIN: publicOrigin,
            HUNT_OVERLAY_KEY: "ef".repeat(32),
          })
        ).ok,
      ).toBe(false);
    expect((await writeHuntOverlayEnvironment(filename, {})).ok).toBe(false);
    expect(await Bun.file(filename).exists()).toBe(false);
    const secret = "invalid-private-key";
    const invalid = await writeHuntOverlayEnvironment(filename, {
      HUNT_OVERLAY_PUBLIC_ORIGIN: "https://overlay.example",
      HUNT_OVERLAY_KEY: secret,
    });
    expect(invalid.ok).toBe(false);
    expect(JSON.stringify(invalid)).not.toContain(secret);
  } finally {
    await rm(directory, { recursive: true });
  }
});
