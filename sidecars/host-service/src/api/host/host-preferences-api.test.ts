import { expect, it } from "bun:test";
import { Hono } from "hono";
import {
  HostPreferences,
  hostPreferencesSchema,
} from "@ghost-stream/domain/host/host-preferences.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { createLocalLedger } from "../../storage/local-ledger";
import { createHostPreferencesApi } from "./host-preferences-api";

function setup(actor: LedgerActor, configured = true) {
  const database = createLocalLedger(":memory:");
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.use("*", async (context, next) => {
    context.set("actor", actor);
    await next();
  });
  app.route(
    "/api/host/preferences",
    createHostPreferencesApi(configured ? database.hostPreferences : null),
  );
  return { database, app };
}

/** A panel in a PUT, including ones the route must refuse. */
type PanelBody = {
  readonly id: string;
  readonly column: string;
  readonly visible?: boolean;
  readonly filter?: { readonly kind: string; readonly kinds?: readonly string[] };
};
/** A layout in a PUT. */
type LayoutBody = {
  readonly name: string;
  readonly split: number;
  readonly panels: readonly PanelBody[];
};
/** A PUT with any JSON body, including ones the route must refuse. */
type PreferencesBody = {
  readonly expectedRevision: number;
  readonly enabledTools?: readonly string[];
  readonly homeLayouts?: { readonly active: number; readonly layouts: readonly LayoutBody[] };
  readonly quickActions?: readonly string[];
};
const { homeLayouts, quickActions, recentEmotes } = HostPreferences.initial;

const put = (body: PreferencesBody) => ({
  method: "PUT",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify(body),
});

it("reads every tool on, saves the owner's choice and refuses a stale revision", async () => {
  const { database, app } = setup(LedgerActor.owner);
  try {
    const initial = hostPreferencesSchema.parse(
      await (await app.request("/api/host/preferences")).json(),
    );
    expect(initial.revision).toBe(0);
    expect(initial.enabledTools).toContain("hunts");
    const saved = await app.request(
      "/api/host/preferences",
      put({ expectedRevision: 0, enabledTools: [] }),
    );
    expect(saved.status).toBe(200);
    expect(await saved.json()).toEqual({
      revision: 1,
      enabledTools: [],
      homeLayouts,
      quickActions,
      recentEmotes,
    });
    const stale = await app.request(
      "/api/host/preferences",
      put({ expectedRevision: 0, enabledTools: ["reports"] }),
    );
    expect(stale.status).toBe(409);
    expect(await (await app.request("/api/host/preferences")).json()).toEqual({
      revision: 1,
      enabledTools: [],
      homeLayouts,
      quickActions,
      recentEmotes,
    });
    const unknown = await app.request(
      "/api/host/preferences",
      put({ expectedRevision: 1, enabledTools: ["chat"] }),
    );
    expect(unknown.status).toBe(400);
  } finally {
    database.close();
  }
});

it("saves layouts, filling missing panels, and refuses a panel twice, an unknown one or clashing names", async () => {
  const { database, app } = setup(LedgerActor.owner);
  try {
    const initial = hostPreferencesSchema.parse(
      await (await app.request("/api/host/preferences")).json(),
    );
    expect(initial.homeLayouts).toEqual(homeLayouts);
    const saved = await app.request(
      "/api/host/preferences",
      put({
        expectedRevision: 0,
        homeLayouts: {
          active: 1,
          layouts: [
            { name: "Default", split: 0.72, panels: [] },
            {
              name: "Raids",
              split: 0.6,
              panels: [
                { id: "chat", column: "side", visible: true },
                { id: "activity_2", column: "main", filter: { kind: "only", kinds: ["raid"] } },
              ],
            },
          ],
        },
      }),
    );
    expect(saved.status).toBe(200);
    const preferences = hostPreferencesSchema.parse(await saved.json());
    expect(preferences.enabledTools).toEqual(initial.enabledTools);
    expect(preferences.quickActions).toEqual(quickActions);
    expect(preferences.homeLayouts.active).toBe(1);
    expect(preferences.homeLayouts.layouts[0]?.panels).toEqual(
      HostPreferences.defaultHomeLayout.panels,
    );
    expect(preferences.homeLayouts.layouts[1]?.panels.map((panel) => panel.id)).toEqual([
      "chat",
      "activity_2",
      "now",
      "workspace",
      "health",
      "activity",
      "stats",
      "mod_actions",
      "automod",
      "unban_requests",
      "active_mods",
      "goals",
      "preview",
      "rewards",
      "whispers",
    ]);
    const layoutsWith = (panels: readonly PanelBody[], name = "Default") =>
      put({
        expectedRevision: 1,
        homeLayouts: { active: 0, layouts: [{ name, split: 0.7, panels }] },
      });
    const twice = layoutsWith([
      { id: "now", column: "main", visible: true },
      { id: "now", column: "side", visible: false },
    ]);
    expect((await app.request("/api/host/preferences", twice)).status).toBe(400);
    const unknown = layoutsWith([{ id: "clips", column: "main", visible: true }]);
    expect((await app.request("/api/host/preferences", unknown)).status).toBe(400);
    const filtered = layoutsWith([
      { id: "health", column: "main", visible: true, filter: { kind: "all" } },
    ]);
    expect((await app.request("/api/host/preferences", filtered)).status).toBe(400);
    const clash = put({
      expectedRevision: 1,
      homeLayouts: {
        active: 0,
        layouts: [
          { name: "Live", split: 0.7, panels: [] },
          { name: "LIVE", split: 0.7, panels: [] },
        ],
      },
    });
    expect((await app.request("/api/host/preferences", clash)).status).toBe(400);
    const nothing = put({ expectedRevision: 1 });
    expect((await app.request("/api/host/preferences", nothing)).status).toBe(400);
  } finally {
    database.close();
  }
});

it("saves the quick actions in order and refuses unknown or repeated ones", async () => {
  const { database, app } = setup(LedgerActor.owner);
  try {
    const saved = await app.request(
      "/api/host/preferences",
      put({ expectedRevision: 0, quickActions: ["clear_chat", "poll", "emote_only"] }),
    );
    expect(saved.status).toBe(200);
    expect(hostPreferencesSchema.parse(await saved.json())).toMatchObject({
      revision: 1,
      homeLayouts,
      quickActions: ["clear_chat", "poll", "emote_only"],
    });
    for (const actions of [["teleport"], ["poll", "poll"]]) {
      const refused = await app.request(
        "/api/host/preferences",
        put({ expectedRevision: 1, quickActions: actions }),
      );
      expect(refused.status).toBe(400);
    }
  } finally {
    database.close();
  }
});

it("refuses members and explains when preferences are unavailable", async () => {
  const member = setup(
    LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(["pairings.manage"])),
  );
  const unavailable = setup(LedgerActor.owner, false);
  try {
    expect((await member.app.request("/api/host/preferences")).status).toBe(403);
    expect(
      (
        await member.app.request(
          "/api/host/preferences",
          put({ expectedRevision: 0, enabledTools: [] }),
        )
      ).status,
    ).toBe(403);
    expect((await unavailable.app.request("/api/host/preferences")).status).toBe(503);
  } finally {
    member.database.close();
    unavailable.database.close();
  }
});
