import { expect, it } from "bun:test";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createLocalLedger } from "../storage/local-ledger";
import { ServiceLayout } from "./service-layout";

it("keeps checkout resources and private state at their workspace locations", () => {
  const layout = ServiceLayout.checkout();
  expect(existsSync(join(layout.migrations, "meta", "_journal.json"))).toBe(true);
  const workspace = join(layout.migrations, "..", "..");
  expect(existsSync(join(workspace, "host-service", "package.json"))).toBe(true);
  expect(layout.overlayAssets).toBe(join(workspace, "overlay", "dist"));
  expect(layout.overlaySettingsFile).toBe(join(workspace, "data", "hunt-overlay.env"));
  expect(layout.defaultDatabase).toBe(join(workspace, "data", "ledger.sqlite"));
});

it("separates embedded compiled resources from per-user private state", () => {
  const layout = ServiceLayout.compiled("/$bunfs/root", "/home/streamer/.local/share/ghost-stream");
  expect(layout).toEqual({
    migrations: "/$bunfs/root/service-resources/migrations",
    overlayAssets: "/$bunfs/root/service-resources/overlay",
    overlaySettingsFile: "/home/streamer/.local/share/ghost-stream/hunt-overlay.env",
    defaultDatabase: "/home/streamer/.local/share/ghost-stream/ledger.sqlite",
  });
});

it("chooses the per-user data directory for each supported platform", () => {
  expect(ServiceLayout.dataDirectory("linux", { XDG_DATA_HOME: "/data/xdg" }, "/home/a")).toEqual({
    ok: true,
    value: "/data/xdg/ghost-stream",
  });
  expect(ServiceLayout.dataDirectory("linux", {}, "/home/a")).toEqual({
    ok: true,
    value: "/home/a/.local/share/ghost-stream",
  });
  // The XDG specification ignores relative values.
  expect(ServiceLayout.dataDirectory("linux", { XDG_DATA_HOME: "relative" }, "/home/a")).toEqual({
    ok: true,
    value: "/home/a/.local/share/ghost-stream",
  });
  const windows = ServiceLayout.dataDirectory(
    "win32",
    { LOCALAPPDATA: "C:\\Users\\a\\AppData\\Local" },
    "C:\\Users\\a",
  );
  expect(windows.ok && windows.value.endsWith("ghost-stream")).toBe(true);
  expect(windows.ok && windows.value.startsWith("C:\\Users\\a\\AppData\\Local")).toBe(true);
});

it("rejects a missing data directory instead of falling back to the working directory", () => {
  const windows = ServiceLayout.dataDirectory("win32", {}, "C:\\Users\\a");
  expect(windows.ok).toBe(false);
  const linux = ServiceLayout.dataDirectory("linux", {}, "");
  expect(linux.ok).toBe(false);
});

it("opens a ledger from an explicit migration folder", () => {
  const database = createLocalLedger(":memory:", {
    migrations: ServiceLayout.checkout().migrations,
  });
  try {
    expect(database.ledger.hunts).toBeDefined();
  } finally {
    database.close();
  }
});
