import { expect, it } from "bun:test";
import {
  HostPreferences,
  homeLayoutsSchema,
  hostPreferencesUpdateSchema,
  optionalTools,
  storedHostPreferencesSchema,
} from "./host-preferences.ts";
import { twitchStreamActivityKinds } from "../twitch/stream/twitch-stream-activity.ts";
import type { HomeLayout } from "./host-preferences.ts";

/** A panel as a client might send it, including ones the schema must refuse. */
type PanelInput = {
  readonly id: string;
  readonly column: string;
  readonly visible?: boolean;
  readonly filter?: { readonly kind: string; readonly kinds?: readonly string[] };
};

const defaultPanels = HostPreferences.defaultHomeLayout.panels;
const named = (name: string, split = 0.72): HomeLayout => ({ name, split, panels: defaultPanels });

const update = (panel: PanelInput) => ({
  expectedRevision: 0,
  homeLayouts: { active: 0, layouts: [{ name: "Default", split: 0.72, panels: [panel] }] },
});
const accepts = (layouts: HomeLayout[], active = 0) =>
  homeLayoutsSchema.safeParse({ active, layouts }).success;

it("starts with every optional tool on, so existing installs keep the tools they use", () => {
  expect(HostPreferences.initial).toMatchObject({ revision: 0, enabledTools: [...optionalTools] });
});

it("normalizes enabled tools into canonical order without duplicates", () => {
  expect(HostPreferences.normalize(["reports", "hunts", "reports"])).toEqual(["hunts", "reports"]);
  expect(HostPreferences.normalize([])).toEqual([]);
});

it("turns game calls on for preferences saved before it could be turned off, and keeps a later choice", () => {
  // Saved before game calls was optional: it was always on, so it stays on, whatever else was turned off.
  expect(HostPreferences.fromStored({ revision: 3, enabledTools: [] }).enabledTools).toEqual([
    "calls",
  ]);
  expect(
    HostPreferences.fromStored({ revision: 3, enabledTools: ["reports"] }).enabledTools,
  ).toEqual(["calls", "reports"]);
  // Saved knowing about it: off stays off.
  const saved = HostPreferences.toStored({ ...HostPreferences.initial, enabledTools: ["reports"] });
  expect(saved.knownTools).toEqual([...optionalTools]);
  expect(HostPreferences.fromStored(saved).enabledTools).toEqual(["reports"]);
});

it("rejects unknown tools and negative revisions", () => {
  expect(
    hostPreferencesUpdateSchema.safeParse({ expectedRevision: 0, enabledTools: ["chat"] }).success,
  ).toBe(false);
  expect(
    hostPreferencesUpdateSchema.safeParse({ expectedRevision: -1, enabledTools: [] }).success,
  ).toBe(false);
});

it("defaults Home to one layout with now, workspace and health beside activity and stream stats, and seven quick actions", () => {
  expect(HostPreferences.initial.homeLayouts).toEqual({
    active: 0,
    layouts: [{ name: "Default", split: 0.72, panels: defaultPanels }],
  });
  expect(defaultPanels).toEqual([
    { id: "now", column: "main", visible: true },
    { id: "workspace", column: "main", visible: true },
    { id: "health", column: "main", visible: true },
    { id: "activity", column: "side", visible: true, filter: { kind: "all" } },
    { id: "stats", column: "side", visible: true },
    { id: "chat", column: "side", visible: false },
    { id: "mod_actions", column: "side", visible: false },
    { id: "automod", column: "side", visible: false },
    { id: "unban_requests", column: "side", visible: false },
    { id: "active_mods", column: "side", visible: false },
    { id: "goals", column: "side", visible: false },
    { id: "preview", column: "main", visible: false },
    { id: "rewards", column: "side", visible: false },
    { id: "whispers", column: "side", visible: false },
  ]);
  expect(HostPreferences.initial.quickActions).toEqual([
    "poll",
    "prediction",
    "ad",
    "raid",
    "shoutout",
    "marker",
    "clip",
  ]);
});

it("keeps each known panel once in its saved order and adds missing ones from the default", () => {
  const panels = HostPreferences.panels([
    { id: "activity", column: "main", visible: false },
    { id: "clips", column: "main", visible: true },
    { id: "activity", column: "side", visible: true },
    { id: "now", column: "side", visible: true },
  ]);
  expect(panels.slice(0, 3)).toEqual([
    { id: "activity", column: "main", visible: false, filter: { kind: "all" } },
    { id: "now", column: "side", visible: true },
    { id: "workspace", column: "main", visible: true },
  ]);
  expect(panels.map((panel) => panel.id).toSorted()).toEqual(
    defaultPanels.map((panel) => panel.id).toSorted(),
  );
  expect(HostPreferences.panels([])).toEqual(defaultPanels);
});

it("keeps extra Activity feeds that are shown, drops hidden ones, and never adds them from the default", () => {
  const panels = HostPreferences.panels([
    { id: "activity_3", column: "main", filter: { kind: "only", kinds: ["raid", "follow"] } },
    { id: "activity_2", column: "side", visible: false },
  ]);
  expect(panels[0]).toEqual({
    id: "activity_3",
    column: "main",
    filter: { kind: "only", kinds: ["follow", "raid"] },
  });
  expect(panels.some((panel) => panel.id === "activity_2")).toBe(false);
  expect(panels).toHaveLength(defaultPanels.length + 1);
});

it("reads a filter naming every kind, or an unreadable one, as all", () => {
  const stored = storedHostPreferencesSchema.parse({
    revision: 1,
    enabledTools: [],
    homeLayouts: {
      active: 0,
      layouts: [
        {
          name: "Default",
          panels: [
            {
              id: "activity",
              column: "side",
              visible: true,
              filter: { kind: "only", kinds: [...twitchStreamActivityKinds] },
            },
            { id: "activity_2", column: "side", filter: { kind: "only", kinds: [] } },
            { id: "activity_4", column: "side", filter: { kind: "only", kinds: ["clips"] } },
          ],
        },
      ],
    },
  });
  const [first] = HostPreferences.fromStored(stored).homeLayouts.layouts;
  expect(first?.panels.slice(0, 3)).toEqual([
    { id: "activity", column: "side", visible: true, filter: { kind: "all" } },
    { id: "activity_2", column: "side", filter: { kind: "all" } },
    { id: "activity_4", column: "side", filter: { kind: "all" } },
  ]);
});

it("refuses a filter on a panel that is not an Activity feed, an empty filter, or a hidden extra feed", () => {
  expect(
    hostPreferencesUpdateSchema.safeParse(
      update({ id: "now", column: "main", visible: true, filter: { kind: "all" } }),
    ).success,
  ).toBe(false);
  expect(
    hostPreferencesUpdateSchema.safeParse(
      update({
        id: "activity",
        column: "side",
        visible: true,
        filter: { kind: "only", kinds: [] },
      }),
    ).success,
  ).toBe(false);
  expect(
    hostPreferencesUpdateSchema.safeParse(
      update({ id: "activity_2", column: "side", visible: false, filter: { kind: "all" } }),
    ).success,
  ).toBe(false);
  expect(
    hostPreferencesUpdateSchema.safeParse(
      update({ id: "activity_2", column: "side", filter: { kind: "only", kinds: ["cheer"] } }),
    ).success,
  ).toBe(true);
});

it("accepts one to five layouts with distinct names and a split in bounds, and an active one among them", () => {
  expect(accepts([named("Default")])).toBe(true);
  expect(
    accepts(
      ["A", "B", "C", "D", "E"].map((name) => named(name)),
      4,
    ),
  ).toBe(true);
  expect(accepts(["A", "B", "C", "D", "E", "F"].map((name) => named(name)))).toBe(false);
  expect(accepts([])).toBe(false);
  expect(accepts([named("Live"), named(" live ")])).toBe(false);
  expect(accepts([named("Live")], 1)).toBe(false);
  expect(accepts([named("")])).toBe(false);
  expect(accepts([named("x".repeat(33))])).toBe(false);
  expect(accepts([named("x".repeat(32))])).toBe(true);
  expect(accepts([named("Wide", 0.44)])).toBe(false);
  expect(accepts([named("Wide", 0.81)])).toBe(false);
  expect(accepts([named("Wide", 0.45)])).toBe(true);
});

it("reads stored layouts leniently: names fixed up, duplicates and extras dropped, split clamped, active kept", () => {
  const read = HostPreferences.layouts({
    active: 2,
    layouts: [
      { name: "  ", split: 0.2, panels: [] },
      { name: "Live", panels: [] },
      { name: "Late", split: 0.95, panels: [] },
      { name: "LIVE", panels: [] },
      { name: "x".repeat(40), panels: [] },
      { name: "Five", panels: [] },
      { name: "Six", panels: [] },
    ],
  });
  expect(read.layouts.map((layout) => [layout.name, layout.split])).toEqual([
    ["Layout 1", 0.45],
    ["Live", 0.72],
    ["Late", 0.8],
    ["x".repeat(32), 0.72],
    ["Five", 0.72],
  ]);
  expect(read.active).toBe(2);
  expect(HostPreferences.layouts({ active: 9, layouts: [] })).toEqual({
    active: 0,
    layouts: [HostPreferences.defaultHomeLayout],
  });
  expect(HostPreferences.layouts({ active: 9, layouts: [{ name: "A", panels: [] }] }).active).toBe(
    0,
  );
});

it("reads the earlier single layout as one named Default, and quick actions without unknown or repeated ones", () => {
  const read = HostPreferences.fromStored({
    revision: 4,
    enabledTools: ["hunts"],
    homeLayout: { panels: [{ id: "chat", column: "main", visible: true }] },
    quickActions: ["clip", "teleport", "shield", "clip"],
  });
  expect(read.homeLayouts.active).toBe(0);
  expect(read.homeLayouts.layouts).toHaveLength(1);
  expect(read.homeLayouts.layouts[0]?.name).toBe("Default");
  expect(read.homeLayouts.layouts[0]?.split).toBe(0.72);
  expect(read.homeLayouts.layouts[0]?.panels[0]).toEqual({
    id: "chat",
    column: "main",
    visible: true,
  });
  expect(read.quickActions).toEqual(["clip", "shield"]);
  expect(HostPreferences.fromStored({ revision: 1, enabledTools: [] }).quickActions).toEqual(
    HostPreferences.defaultQuickActions,
  );
});

it("rejects unknown or repeated quick actions, and an update that changes nothing", () => {
  expect(
    hostPreferencesUpdateSchema.safeParse({ expectedRevision: 0, quickActions: ["teleport"] })
      .success,
  ).toBe(false);
  expect(
    hostPreferencesUpdateSchema.safeParse({ expectedRevision: 0, quickActions: ["clip", "clip"] })
      .success,
  ).toBe(false);
  expect(
    hostPreferencesUpdateSchema.safeParse({ expectedRevision: 0, quickActions: [] }).success,
  ).toBe(true);
  expect(hostPreferencesUpdateSchema.safeParse({ expectedRevision: 0 }).success).toBe(false);
  const panel = { id: "now", column: "main", visible: true };
  expect(
    hostPreferencesUpdateSchema.safeParse({
      expectedRevision: 0,
      homeLayouts: { active: 0, layouts: [{ name: "A", split: 0.6, panels: [panel, panel] }] },
    }).success,
  ).toBe(false);
});
