import { expect, it } from "bun:test";
import {
  createHostEvents,
  hostEventChangeSchema,
  hostEventClosedSchema,
  hostEventSnapshotSchema,
} from "@ghost-stream/domain/host/host-events.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { HostRoster } from "@ghost-stream/domain/host/host-roster.ts";
import { createHostEventSources, PublishingStores } from "../../server/host-event-sources";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";

const crew = twitchUserIdSchema.parse("2002");
const huntInput = {
  title: "Saturday collection",
  currency: "ARS",
  startTarget: "2000000",
  date: "2026-11-10",
  fallbackExpectedX: "100",
};

const actingAs = (actor: string) => ({ headers: { "X-Test-Actor": actor } });

type SseEvent = { readonly event: string; readonly data: string };

/** Reads SSE events from a streaming response, skipping heartbeats. */
function reader(response: Response) {
  const body = response.body?.getReader();
  if (!body) throw new Error("Missing event stream body");
  const decoder = new TextDecoder();
  let buffer = "";
  return {
    async next(timeoutMs = 2000): Promise<SseEvent> {
      const deadline = Date.now() + timeoutMs;
      for (;;) {
        const boundary = buffer.indexOf("\n\n");
        if (boundary >= 0) {
          const block = buffer.slice(0, boundary);
          buffer = buffer.slice(boundary + 2);
          const lines = block.split("\n");
          const event = lines.find((line) => line.startsWith("event: "))?.slice(7);
          const data = lines.find((line) => line.startsWith("data: "))?.slice(6);
          if (event !== undefined && data !== undefined) return { event, data };
          continue;
        }
        const remaining = deadline - Date.now();
        if (remaining <= 0) throw new Error("Timed out waiting for an event");
        const chunk = await Promise.race([
          body.read(),
          new Promise<null>((resolve) => setTimeout(() => resolve(null), remaining)),
        ]);
        if (chunk === null) throw new Error("Timed out waiting for an event");
        if (chunk.done) throw new Error("Event stream ended");
        buffer += decoder.decode(chunk.value, { stream: true });
      }
    },
    cancel: () => body.cancel(),
  };
}

function fixture() {
  const database = createLocalLedger(":memory:");
  const hub = createHostEvents();
  const ledger = {
    ...database.ledger,
    hunts: PublishingStores.hunts(database.ledger.hunts, hub),
    overlays: PublishingStores.overlays(database.ledger.overlays, hub),
  };
  const members = PublishingStores.members(database.hostMembers, hub);
  const actors = new Map<string, LedgerResult<LedgerActor>>([
    ["owner", LedgerResult.ok(LedgerActor.owner)],
  ]);
  const app = createLedgerApi({
    ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    now: () => new Date("2026-11-10T12:00:00.000Z"),
    members,
    // The test header names the actor; real listeners resolve owner credentials or member sessions.
    resolveActor: async (request) =>
      actors.get(request.headers.get("X-Test-Actor") ?? "") ??
      LedgerResult.error("access_denied", "Unknown test actor."),
    events: {
      hub,
      sources: createHostEventSources(ledger, {
        runtime: null,
        roster: HostRoster.fixed(null, []),
      }),
    },
  });
  const pair = (grants: ToolGrant[]) => {
    const normalized = ToolGrants.normalize(grants);
    const added = members.add({
      userId: crew,
      login: "crew",
      grants: normalized,
      revision: 0,
      pairedAt: "2026-11-10T12:00:00.000Z",
    });
    if (!added.ok) throw new Error(added.error.message);
    actors.set("crew", LedgerResult.ok(LedgerActor.member(crew, normalized)));
  };
  return { database, app, members, actors, as: actingAs, pair };
}

it("snapshots the owner's domains and streams hunt and widget-target changes from real writers", async () => {
  const f = fixture();
  try {
    const response = await f.app.request("/api/events", f.as("owner"));
    expect(response.headers.get("Content-Type")).toContain("text/event-stream");
    const events = reader(response);
    const first = await events.next();
    expect(first.event).toBe("snapshot");
    const snapshot = hostEventSnapshotSchema.parse(JSON.parse(first.data));
    expect(snapshot.domains.grants.value.role).toBe("owner");
    expect(snapshot.domains.hunt?.value).toEqual({ active: null });
    expect(snapshot.domains["widget-target"]?.value).toEqual({
      configured: false,
      targetHuntId: null,
    });

    const created = await f.app.request("/api/hunts", {
      method: "POST",
      headers: { "X-Test-Actor": "owner", "Content-Type": "application/json" },
      body: JSON.stringify(huntInput),
    });
    expect(created.status).toBe(201);
    const changes = [await events.next(), await events.next()].map((event) =>
      hostEventChangeSchema.parse(JSON.parse(event.data)),
    );
    const hunt = changes.find((change) => change.domain === "hunt");
    expect(hunt?.domain === "hunt" && hunt.value.active?.title).toBe("Saturday collection");
    expect(hunt?.revision).toBe(1);
    // Hunt writes can move the widget target, so the stream re-reads it too.
    const target = changes.find((change) => change.domain === "widget-target");
    const stored = await f.database.ledger.overlays.read("owner");
    expect(target?.value).toEqual({
      configured: stored.ok && stored.value !== null,
      targetHuntId: stored.ok ? (stored.value?.targetHuntId ?? null) : "unreadable",
    });
    await events.cancel();
  } finally {
    f.database.close();
  }
});

it("filters domains by grants, re-snapshots on a grant change and closes on revocation", async () => {
  const f = fixture();
  try {
    f.pair(["widgets"]);
    const events = reader(await f.app.request("/api/events", f.as("crew")));
    const initial = hostEventSnapshotSchema.parse(JSON.parse((await events.next()).data));
    expect(initial.domains.grants.value).toEqual({ role: "member", grants: ["widgets"] });
    expect(initial.domains.hunt).toBeUndefined();
    expect(initial.domains["widget-target"]).toBeDefined();

    const updated = f.members.updateGrants(crew, 0, ToolGrants.normalize(["hunts", "widgets"]));
    if (!updated.ok) throw new Error(updated.error.message);
    f.actors.set("crew", LedgerResult.ok(LedgerActor.member(crew, updated.value.grants)));
    const refreshed = await events.next();
    expect(refreshed.event).toBe("snapshot");
    expect(hostEventSnapshotSchema.parse(JSON.parse(refreshed.data)).domains.hunt).toBeDefined();

    f.actors.set("crew", LedgerResult.error("access_denied", "This device's pairing was revoked."));
    expect(f.members.revoke(crew, 1).ok).toBe(true);
    const closed = await events.next();
    expect(closed.event).toBe("closed");
    expect(hostEventClosedSchema.parse(JSON.parse(closed.data)).reason).toBe("revoked");
  } finally {
    f.database.close();
  }
});

it("refuses unauthenticated streams and closes an actor's oldest view beyond the limit", async () => {
  const f = fixture();
  try {
    expect((await f.app.request("/api/events")).status).toBe(403);
    const views = [];
    for (let index = 0; index < 9; index++) {
      const view = reader(await f.app.request("/api/events", f.as("owner")));
      expect((await view.next()).event).toBe("snapshot");
      views.push(view);
    }
    const oldest = await views[0]?.next();
    expect(oldest?.event).toBe("closed");
    expect(hostEventClosedSchema.parse(JSON.parse(oldest?.data ?? "{}")).reason).toBe("replaced");
    await Promise.all(views.slice(1).map((view) => view.cancel()));
  } finally {
    f.database.close();
  }
});
