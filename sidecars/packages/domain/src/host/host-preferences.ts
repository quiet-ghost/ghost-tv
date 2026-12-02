import { z } from "zod";
import type { LedgerResult } from "../ledger-result.ts";
import {
  twitchStreamActivityKindSchema,
  twitchStreamActivityKinds,
} from "../twitch/stream/twitch-stream-activity.ts";
import type { TwitchStreamActivityKind } from "../twitch/stream/twitch-stream-activity.ts";

/**
 * Tools the owner can turn off for their own install, all in the "Gambling & ledger" group. Stream tools (chat,
 * giveaways, widgets, members) are always on and have no entry here.
 */
export const optionalTools = [
  "calls",
  "hunts",
  "game-picker",
  "ante-prices",
  "reports",
  "imports",
  "account",
] as const;
export const optionalToolSchema = z.enum(optionalTools);
export type OptionalTool = z.infer<typeof optionalToolSchema>;
/**
 * The optional tools before stored preferences recorded which ones they knew (`knownTools`). A tool missing from a
 * row's known tools was always on when it was saved, so it reads as on.
 */
const firstOptionalTools: readonly OptionalTool[] = [
  "hunts",
  "game-picker",
  "ante-prices",
  "reports",
  "imports",
  "account",
];

/** The desktop Home page's panels other than the Activity feeds. */
const homeFixedPanelIds = [
  "now",
  "workspace",
  "health",
  "chat",
  "mod_actions",
  "automod",
  "unban_requests",
  "active_mods",
  "goals",
  "stats",
  "preview",
  "rewards",
  "whispers",
] as const;
/** Activity feeds added beside the first one; each is shown, or absent from the layout. */
const homeExtraActivityIds = ["activity_2", "activity_3", "activity_4"] as const;
/** Every Home panel: the fixed ones, the first Activity feed and up to three more. */
export const homePanelIds = [
  "now",
  "activity",
  "workspace",
  "health",
  "chat",
  "mod_actions",
  "automod",
  "unban_requests",
  "active_mods",
  "goals",
  "stats",
  "preview",
  "rewards",
  "whispers",
  ...homeExtraActivityIds,
] as const;
export const homePanelIdSchema = z.enum(homePanelIds);
export type HomePanelId = z.infer<typeof homePanelIdSchema>;
export const homeColumnSchema = z.enum(["main", "side"]);
export type HomeColumn = z.infer<typeof homeColumnSchema>;

/** What an Activity panel lists: everything, or only some kinds (at least one, each once). */
export const homeActivityFilterSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("all") }),
  z.strictObject({
    kind: z.literal("only"),
    kinds: z
      .array(twitchStreamActivityKindSchema)
      .min(1)
      .max(twitchStreamActivityKinds.length)
      .refine((kinds) => new Set(kinds).size === kinds.length, {
        message: "Each activity kind can appear only once.",
      }),
  }),
]);
export type HomeActivityFilter = z.infer<typeof homeActivityFilterSchema>;

/**
 * A panel's place. Only Activity panels carry a filter; extra Activity feeds have no `visible`, since hiding one removes
 * it.
 */
export const homePanelSchema = z.union([
  z.strictObject({
    id: z.literal("activity"),
    column: homeColumnSchema,
    visible: z.boolean(),
    filter: homeActivityFilterSchema,
  }),
  z.strictObject({
    id: z.enum(homeExtraActivityIds),
    column: homeColumnSchema,
    filter: homeActivityFilterSchema,
  }),
  z.strictObject({
    id: z.enum(homeFixedPanelIds),
    column: homeColumnSchema,
    visible: z.boolean(),
  }),
]);
export type HomePanel = z.infer<typeof homePanelSchema>;

/** The main column's share of the width. */
export const homeSplit = { min: 0.45, max: 0.8, initial: 0.72 } as const;
export const homeLayoutLimit = 5;
export const homeLayoutNameSchema = z.string().trim().min(1).max(32);

/** One named arrangement: each panel at most once, in the order shown within its column, and the column split. */
export const homeLayoutSchema = z.object({
  name: homeLayoutNameSchema,
  split: z.number().min(homeSplit.min).max(homeSplit.max),
  panels: z
    .array(homePanelSchema)
    .max(homePanelIds.length)
    .refine((panels) => new Set(panels.map((panel) => panel.id)).size === panels.length, {
      message: "Each Home panel can appear only once.",
    }),
});
export type HomeLayout = z.infer<typeof homeLayoutSchema>;

const nameKey = (name: string) => name.trim().toLowerCase();

/** The saved layouts (1 to 5, names unique ignoring case) and which one Home shows. */
export const homeLayoutsSchema = z
  .object({
    active: z.number().int().nonnegative(),
    layouts: z.array(homeLayoutSchema).min(1).max(homeLayoutLimit),
  })
  .refine((saved) => saved.active < saved.layouts.length, {
    message: "The active layout must be one of the saved layouts.",
  })
  .refine(
    (saved) =>
      new Set(saved.layouts.map((layout) => nameKey(layout.name))).size === saved.layouts.length,
    { message: "Each layout needs its own name." },
  );
export type HomeLayouts = z.infer<typeof homeLayoutsSchema>;

/** The buttons Home's quick-action strip can hold. */
export const homeQuickActions = [
  "poll",
  "prediction",
  "ad",
  "raid",
  "shoutout",
  "marker",
  "clip",
  "shield",
  "clear_chat",
  "announcement",
  "slow",
  "followers_only",
  "subscribers_only",
  "emote_only",
  "unique_chat",
] as const;
export const homeQuickActionSchema = z.enum(homeQuickActions);
export type HomeQuickAction = z.infer<typeof homeQuickActionSchema>;
/** The strip's actions in order, each at most once. */
export const homeQuickActionsSchema = z
  .array(homeQuickActionSchema)
  .max(homeQuickActions.length)
  .refine((actions) => new Set(actions).size === actions.length, {
    message: "Each quick action can appear only once.",
  });

/** Emote names the chat picker shows as Recent on this install, newest first. */
export const recentEmoteLimit = 24;
const emoteNameSchema = z.string().min(1).max(128);
export const recentEmotesSchema = z
  .array(emoteNameSchema)
  .max(recentEmoteLimit)
  .refine((names) => new Set(names).size === names.length, {
    message: "Each recent emote can appear only once.",
  });

const defaultQuickActions: HomeQuickAction[] = [
  "poll",
  "prediction",
  "ad",
  "raid",
  "shoutout",
  "marker",
  "clip",
];

const defaultHomeLayout: HomeLayout = {
  name: "Default",
  split: homeSplit.initial,
  panels: [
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
  ],
};

/**
 * The owner's saved choices. `revision` 0 means never saved: every optional tool is on, Home has its one default
 * layout and the strip its default actions.
 */
export const hostPreferencesSchema = z.object({
  revision: z.number().int().nonnegative(),
  enabledTools: z.array(optionalToolSchema).max(optionalTools.length),
  homeLayouts: homeLayoutsSchema,
  quickActions: homeQuickActionsSchema,
  /** Absent from preferences saved before the emote picker remembered emotes. */
  recentEmotes: recentEmotesSchema.default([]),
});
export type HostPreferences = z.infer<typeof hostPreferencesSchema>;

/**
 * A change, conditional on the revision the client read; a part left out (or `null`) keeps its saved value. Nullable
 * rather than only optional, so a generated client keeps an empty list (every tool off, no quick action) distinct from
 * "unchanged".
 */
export const hostPreferencesUpdateSchema = z
  .object({
    expectedRevision: z.number().int().nonnegative(),
    enabledTools: z.array(optionalToolSchema).max(optionalTools.length).nullish(),
    homeLayouts: homeLayoutsSchema.nullish(),
    quickActions: homeQuickActionsSchema.nullish(),
    recentEmotes: recentEmotesSchema.nullish(),
  })
  .refine(
    (update) =>
      update.enabledTools != null ||
      update.homeLayouts != null ||
      update.quickActions != null ||
      update.recentEmotes != null,
    { message: "Send enabledTools, homeLayouts, quickActions, recentEmotes or any of them." },
  );
export type HostPreferencesUpdate = z.infer<typeof hostPreferencesUpdateSchema>;

/** A panel as any version saved it: an id this version may not know, and a filter it may not read. */
const storedPanelSchema = z.object({
  id: z.string(),
  column: homeColumnSchema,
  visible: z.boolean().optional(),
  /** An unreadable filter reads as none, which shows everything. */
  filter: homeActivityFilterSchema.optional().catch(undefined),
});
type StoredPanel = z.infer<typeof storedPanelSchema>;
const storedLayoutSchema = z.object({
  name: z.string(),
  split: z.number().optional(),
  panels: z.array(storedPanelSchema).max(50),
});
type StoredLayout = z.infer<typeof storedLayoutSchema>;

/**
 * Preferences as saved by any version: before Home could be arranged, with the single `homeLayout` of before saved
 * layouts, or naming a panel or action this version does not know, it still reads.
 */
export const storedHostPreferencesSchema = z.object({
  revision: z.number().int().nonnegative(),
  enabledTools: z.array(optionalToolSchema).max(optionalTools.length),
  homeLayout: z.object({ panels: z.array(storedPanelSchema).max(50) }).optional(),
  homeLayouts: z
    .object({
      active: z.number().int().nonnegative(),
      layouts: z.array(storedLayoutSchema).max(20),
    })
    .optional(),
  quickActions: z.array(z.string()).max(50).optional(),
  recentEmotes: z.array(z.string()).max(100).optional(),
  /** The optional tools the saving version knew; absent before it was recorded (`firstOptionalTools`). */
  knownTools: z.array(z.string()).max(50).optional(),
});
export type StoredHostPreferences = z.infer<typeof storedHostPreferencesSchema>;

export type HostPreferencesStore = {
  read(): LedgerResult<HostPreferences>;
  /** Saves the parts `update` names only while the stored revision is its `expectedRevision`; returns the new preferences. */
  write(update: HostPreferencesUpdate): LedgerResult<HostPreferences>;
};

/** Canonical order, no duplicates. */
function normalize(tools: Iterable<OptionalTool>): OptionalTool[] {
  const held = new Set(tools);
  return optionalTools.filter((tool) => held.has(tool));
}

const isFixedPanelId = (id: string): id is (typeof homeFixedPanelIds)[number] =>
  homeFixedPanelIds.some((known) => known === id);
const isExtraActivityId = (id: string): id is (typeof homeExtraActivityIds)[number] =>
  homeExtraActivityIds.some((known) => known === id);

/** A filter in canonical kind order; naming every kind, or none saved, is "all". */
function readFilter(stored: HomeActivityFilter | undefined): HomeActivityFilter {
  if (stored === undefined || stored.kind === "all") return { kind: "all" };
  const held = new Set<TwitchStreamActivityKind>(stored.kinds);
  if (held.size === 0 || held.size === twitchStreamActivityKinds.length) return { kind: "all" };
  return { kind: "only", kinds: twitchStreamActivityKinds.filter((kind) => held.has(kind)) };
}

function readPanel(stored: StoredPanel): HomePanel | null {
  const { id, column } = stored;
  const visible = stored.visible ?? true;
  if (id === "activity") return { id, column, visible, filter: readFilter(stored.filter) };
  // An extra feed saved hidden is gone.
  if (isExtraActivityId(id))
    return visible ? { id, column, filter: readFilter(stored.filter) } : null;
  if (isFixedPanelId(id)) return { id, column, visible };
  return null;
}

/** `panels` in their saved order, each known panel once, then any panel missing in its default place and visibility. */
function readPanels(stored: readonly StoredPanel[]): HomePanel[] {
  const kept: HomePanel[] = [];
  for (const entry of stored) {
    const read = readPanel(entry);
    if (read && !kept.some((held) => held.id === read.id)) kept.push(read);
  }
  const missing = defaultHomeLayout.panels.filter(
    (known) => !kept.some((held) => held.id === known.id),
  );
  return [...kept, ...missing];
}

const clampSplit = (split: number | undefined) =>
  split === undefined || !Number.isFinite(split)
    ? homeSplit.initial
    : Math.min(homeSplit.max, Math.max(homeSplit.min, split));

/** A stored layout as this version shows it: a usable name, a split within bounds and every known panel once. */
function readLayout(stored: StoredLayout, index: number): HomeLayout {
  const name = stored.name.trim().slice(0, 32).trim();
  return {
    name: name.length > 0 ? name : `Layout ${index + 1}`,
    split: clampSplit(stored.split),
    panels: readPanels(stored.panels),
  };
}

/** At most five layouts with distinct names (a later duplicate is dropped), at least the default, and a valid active one. */
function readLayouts(stored: { active: number; layouts: readonly StoredLayout[] }): HomeLayouts {
  const kept: HomeLayout[] = [];
  let active = 0;
  stored.layouts.forEach((entry, index) => {
    const read = readLayout(entry, index);
    if (
      kept.length >= homeLayoutLimit ||
      kept.some((held) => nameKey(held.name) === nameKey(read.name))
    )
      return;
    if (index === stored.active) active = kept.length;
    kept.push(read);
  });
  return kept.length === 0
    ? { active: 0, layouts: [defaultHomeLayout] }
    : { active, layouts: kept };
}

const isQuickAction = (id: string): id is HomeQuickAction =>
  homeQuickActions.some((known) => known === id);

/** Known actions once each, in their saved order. */
function readQuickActions(stored: readonly string[]): HomeQuickAction[] {
  const kept: HomeQuickAction[] = [];
  for (const id of stored) if (isQuickAction(id) && !kept.includes(id)) kept.push(id);
  return kept;
}

/** Usable names once each, newest first, at most `recentEmoteLimit`. */
function readRecentEmotes(stored: readonly string[]): string[] {
  const kept: string[] = [];
  for (const name of stored)
    if (emoteNameSchema.safeParse(name).success && !kept.includes(name)) kept.push(name);
  return kept.slice(0, recentEmoteLimit);
}

export const HostPreferences = {
  /** An install that never saved a choice keeps every tool someone may already use. */
  initial: {
    revision: 0,
    enabledTools: [...optionalTools],
    homeLayouts: { active: 0, layouts: [defaultHomeLayout] },
    quickActions: defaultQuickActions,
    recentEmotes: [],
  } satisfies HostPreferences,
  defaultHomeLayout,
  defaultQuickActions,
  normalize,
  /** Every known panel once: unknown ones dropped, missing ones added from the default. */
  panels: readPanels,
  /** Saved layouts as this version shows them. */
  layouts: readLayouts,
  quickActions: readQuickActions,
  recentEmotes: readRecentEmotes,
  /** Preferences as stored, with the tools this version knows, so a tool added later reads as on. */
  toStored: (preferences: HostPreferences): StoredHostPreferences => ({
    ...preferences,
    knownTools: [...optionalTools],
  }),
  /** Saved preferences as this version reads them; a single `homeLayout` reads as one layout named "Default". */
  fromStored: (stored: StoredHostPreferences): HostPreferences => ({
    revision: stored.revision,
    enabledTools: normalize([
      ...stored.enabledTools,
      // Tools added since the row was saved were on then, so they stay on until turned off.
      ...optionalTools.filter((tool) => !(stored.knownTools ?? firstOptionalTools).includes(tool)),
    ]),
    homeLayouts: stored.homeLayouts
      ? readLayouts(stored.homeLayouts)
      : {
          active: 0,
          layouts: [readLayout({ name: "Default", panels: stored.homeLayout?.panels ?? [] }, 0)],
        },
    quickActions: stored.quickActions ? readQuickActions(stored.quickActions) : defaultQuickActions,
    recentEmotes: readRecentEmotes(stored.recentEmotes ?? []),
  }),
} as const;
