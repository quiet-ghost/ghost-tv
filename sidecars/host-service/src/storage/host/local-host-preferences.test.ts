import { expect, it } from "bun:test";
import { Database } from "bun:sqlite";
import { HostPreferences } from "@ghost-stream/domain/host/host-preferences.ts";
import type { HomeLayouts } from "@ghost-stream/domain/host/host-preferences.ts";
import { createLocalLedger } from "../local-ledger";
import { createLocalHostPreferences } from "./local-host-preferences";

const { homeLayouts, quickActions, recentEmotes } = HostPreferences.initial;

it("reads every tool on until saved, then saves conditional on the revision read", () => {
  const database = createLocalLedger(":memory:");
  try {
    const store = database.hostPreferences;
    expect(store.read()).toEqual({ ok: true, value: HostPreferences.initial });
    expect(
      store.write({ expectedRevision: 0, enabledTools: ["reports", "hunts", "reports"] }),
    ).toEqual({
      ok: true,
      value: {
        revision: 1,
        enabledTools: ["hunts", "reports"],
        homeLayouts,
        quickActions,
        recentEmotes,
      },
    });
    expect(store.write({ expectedRevision: 0, enabledTools: [] })).toMatchObject({
      ok: false,
      error: { code: "owner_conflict" },
    });
    expect(store.read()).toEqual({
      ok: true,
      value: {
        revision: 1,
        enabledTools: ["hunts", "reports"],
        homeLayouts,
        quickActions,
        recentEmotes,
      },
    });
    expect(store.write({ expectedRevision: 1, enabledTools: [] })).toEqual({
      ok: true,
      value: { revision: 2, enabledTools: [], homeLayouts, quickActions, recentEmotes },
    });
  } finally {
    database.close();
  }
});

it("saves the layouts on their own, keeping the tools and actions, and fills in missing panels", () => {
  const database = createLocalLedger(":memory:");
  try {
    const store = database.hostPreferences;
    store.write({ expectedRevision: 0, enabledTools: ["reports"] });
    const arranged: HomeLayouts = {
      active: 1,
      layouts: [
        HostPreferences.defaultHomeLayout,
        {
          name: "Just chatting",
          split: 0.5,
          panels: [
            { id: "chat", column: "main", visible: true },
            { id: "activity_2", column: "side", filter: { kind: "only", kinds: ["raid"] } },
          ],
        },
      ],
    };
    const saved = store.write({ expectedRevision: 1, homeLayouts: arranged });
    if (!saved.ok) throw new Error(saved.error.message);
    expect(saved.value.revision).toBe(2);
    expect(saved.value.enabledTools).toEqual(["reports"]);
    expect(saved.value.quickActions).toEqual(quickActions);
    expect(saved.value.homeLayouts.active).toBe(1);
    const chatting = saved.value.homeLayouts.layouts[1];
    expect(chatting?.name).toBe("Just chatting");
    expect(chatting?.split).toBe(0.5);
    expect(chatting?.panels.slice(0, 3)).toEqual([
      { id: "chat", column: "main", visible: true },
      { id: "activity_2", column: "side", filter: { kind: "only", kinds: ["raid"] } },
      { id: "now", column: "main", visible: true },
    ]);
    expect(chatting?.panels).toHaveLength(HostPreferences.defaultHomeLayout.panels.length + 1);
    expect(store.read()).toEqual(saved);
  } finally {
    database.close();
  }
});

it("saves the quick actions on their own, keeping the layouts", () => {
  const database = createLocalLedger(":memory:");
  try {
    const store = database.hostPreferences;
    const saved = store.write({ expectedRevision: 0, quickActions: ["shield", "poll", "slow"] });
    expect(saved).toEqual({
      ok: true,
      value: {
        revision: 1,
        enabledTools: HostPreferences.initial.enabledTools,
        homeLayouts,
        quickActions: ["shield", "poll", "slow"],
        recentEmotes,
      },
    });
    expect(store.write({ expectedRevision: 1, quickActions: [] })).toMatchObject({
      ok: true,
      value: { revision: 2, quickActions: [] },
    });
    expect(store.read()).toMatchObject({ ok: true, value: { quickActions: [] } });
  } finally {
    database.close();
  }
});

it("remembers recent emotes on their own, newest first, and reads only usable names", () => {
  const database = createLocalLedger(":memory:");
  try {
    const store = database.hostPreferences;
    expect(store.write({ expectedRevision: 0, recentEmotes: ["catJAM", "Kappa"] })).toMatchObject({
      ok: true,
      value: { revision: 1, quickActions, recentEmotes: ["catJAM", "Kappa"] },
    });
    expect(store.write({ expectedRevision: 1, quickActions: [] })).toMatchObject({
      ok: true,
      value: { recentEmotes: ["catJAM", "Kappa"] },
    });
  } finally {
    database.close();
  }
  expect(HostPreferences.recentEmotes(["EZ", "", "EZ", "x".repeat(129), "LUL"])).toEqual([
    "EZ",
    "LUL",
  ]);
  expect(
    HostPreferences.recentEmotes(Array.from({ length: 40 }, (_, index) => `e${index}`)),
  ).toHaveLength(24);
});

it("reads a row saved before Home could be arranged, with the earlier single layout, or by a newer version", () => {
  const sqlite = new Database(":memory:", { strict: true });
  try {
    sqlite.run(
      "CREATE TABLE host_preferences (slot INTEGER PRIMARY KEY, revision INTEGER NOT NULL, payload TEXT NOT NULL)",
    );
    const store = createLocalHostPreferences(sqlite);
    const save = (payload: string) =>
      sqlite
        .query(
          "INSERT INTO host_preferences (slot, revision, payload) VALUES (1, 3, ?) ON CONFLICT(slot) DO UPDATE SET payload = excluded.payload",
        )
        .run(payload);
    save(JSON.stringify({ revision: 3, enabledTools: ["hunts"] }));
    // Saved before game calls could be turned off, when it was always on: it reads as on.
    expect(store.read()).toEqual({
      ok: true,
      value: {
        revision: 3,
        enabledTools: ["calls", "hunts"],
        homeLayouts,
        quickActions,
        recentEmotes,
      },
    });
    save(
      JSON.stringify({
        revision: 3,
        enabledTools: ["hunts"],
        homeLayout: {
          panels: [
            { id: "clips", column: "main", visible: true },
            { id: "health", column: "side", visible: false },
          ],
        },
      }),
    );
    const read = store.read();
    if (!read.ok) throw new Error(read.error.message);
    expect(read.value.homeLayouts.active).toBe(0);
    expect(read.value.homeLayouts.layouts).toHaveLength(1);
    const [only] = read.value.homeLayouts.layouts;
    expect(only?.name).toBe("Default");
    expect(only?.split).toBe(0.72);
    expect(only?.panels.map((panel) => panel.id)).toEqual([
      "health",
      "now",
      "workspace",
      "activity",
      "stats",
      "chat",
      "mod_actions",
      "automod",
      "unban_requests",
      "active_mods",
      "goals",
      "preview",
      "rewards",
      "whispers",
    ]);
    expect(only?.panels[0]).toEqual({ id: "health", column: "side", visible: false });
    expect(read.value.quickActions).toEqual(quickActions);
    save(
      JSON.stringify({
        revision: 3,
        enabledTools: [],
        homeLayouts: {
          active: 1,
          layouts: [
            { name: "Default", split: 0.72, panels: [] },
            { name: "Future", split: 0.6, panels: [{ id: "clips", column: "main" }] },
          ],
        },
        quickActions: ["clip", "teleport"],
      }),
    );
    const newer = store.read();
    if (!newer.ok) throw new Error(newer.error.message);
    expect(newer.value.homeLayouts.active).toBe(1);
    expect(newer.value.homeLayouts.layouts[1]?.panels).toEqual(
      HostPreferences.defaultHomeLayout.panels,
    );
    expect(newer.value.quickActions).toEqual(["clip"]);
  } finally {
    sqlite.close();
  }
});
