import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { createLedgerApi } from "../ledger-api";
import {
  bonusHuntSchema,
  bonusHuntMutationSchema,
  bonusHuntPageSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { BonusHuntCommandInput } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { bonusGameContextSchema } from "@ghost-stream/domain/hunts/bonus-game-context.ts";
import {
  gameCatalogSearchSchema,
  playedGamesSchema,
} from "@ghost-stream/domain/catalog/game-catalog.ts";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import { BonusHuntReport } from "@ghost-stream/domain/hunts/bonus-hunt-report.ts";
import { bonusGameSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { bonusHuntHistoryViewSchema } from "@ghost-stream/domain/hunts/bonus-hunt-history-view.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("lets a member with the hunts grant create a hunt and refuses members without it", async () => {
  const database = createLocalLedger(":memory:");
  let actor = member("history.read");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-09-19T12:00:00.000Z"),
  });
  const input = {
    title: "Saturday collection",
    currency: "ARS",
    startTarget: "2000000",
    date: "2026-09-19",
    fallbackExpectedX: "100",
  };
  try {
    const forbidden = await app.request("/api/hunts", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(input),
    });
    expect(forbidden.status).toBe(403);
    actor = member("hunts");
    const created = await app.request("/api/hunts?profile=owner", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(input),
    });
    expect(created.status).toBe(201);
    expect(await created.json()).toMatchObject({
      title: "Saturday collection",
      profileId: "owner",
      currency: "ARS",
      phase: { kind: "collecting" },
      entries: [],
      revision: 0,
    });
    const listed = await app.request("/api/hunts?profile=owner");
    expect(listed.status).toBe(200);
    expect(await listed.json()).toMatchObject({ canEdit: true, total: 1 });
  } finally {
    database.close();
  }
});

it("returns the owner's resumable hunt independently of the selected history page", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-19T12:00:00.000Z"),
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  const create = async (title: string) =>
    bonusHuntSchema.parse(
      await (
        await post(
          "/api/hunts",
          JSON.stringify({
            title,
            currency: "USD",
            startTarget: "100",
            date: "2026-09-19",
            fallbackExpectedX: null,
          }),
        )
      ).json(),
    );
  try {
    for (let index = 0; index < 13; index += 1) {
      const hunt = await create(`Archived ${index}`);
      expect(
        (
          await post(
            `/api/hunts/${hunt.id}/commands`,
            JSON.stringify({ revision: hunt.revision, command: { kind: "archive" } }),
          )
        ).status,
      ).toBe(200);
    }
    const current = await create("Still collecting");
    const page = bonusHuntPageSchema.parse(await (await app.request("/api/hunts?page=2")).json());
    expect(page.page).toBe(2);
    expect(page.items).toHaveLength(2);
    expect(page.items.some((hunt) => hunt.id === current.id)).toBe(false);
    expect(page.active?.id).toBe(current.id);
    expect(page.canEdit).toBe(true);
  } finally {
    database.close();
  }
});

it("uses owner-and-badge-specific completed bonus history while exposing imported play separately", async () => {
  const database = createLocalLedger(":memory:");
  let actor: LedgerActor = LedgerActor.owner;
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline") },
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-09-19T12:00:00.000Z"),
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  const create = async (title: string) =>
    bonusHuntSchema.parse(
      await (
        await post(
          "/api/hunts",
          JSON.stringify({
            title,
            currency: "USD",
            startTarget: "100",
            date: "2026-09-19",
            fallbackExpectedX: "75",
          }),
        )
      ).json(),
    );
  const game = {
    key: "client-key-is-not-authoritative",
    source: "manual" as const,
    title: "Fixture Slot",
    provider: "Fixture",
    imageUrl: null,
  };
  try {
    const upload = new FormData();
    upload.set("profile", "owner");
    upload.set(
      "file",
      new File(
        [
          "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At\nordinary,Fixture Slot,Fixture,2,150,300,USD,complete,2026/09/18 10:00:00,2026/09/18 10:00:01",
        ],
        "play.csv",
      ),
    );
    expect((await app.request("/api/imports", { method: "POST", body: upload })).status).toBe(200);
    let hunt = await create("Previous bonuses");
    const command = async (action: BonusHuntCommandInput) => {
      const result = await post(
        `/api/hunts/${hunt.id}/commands`,
        JSON.stringify({ revision: hunt.revision, command: action }),
      );
      expect(result.status).toBe(200);
      hunt = bonusHuntMutationSchema.parse(await result.json()).hunt;
    };
    for (const badge of ["none", "none", "super"] as const)
      await command({
        kind: "add",
        entry: { game, currency: "USD", stake: "1", badge: { kind: badge }, note: "" },
      });
    await command({ kind: "start" });
    const payouts = ["100", "0", "1000"];
    for (const [index, entry] of hunt.entries.entries()) {
      const payout = payouts[index];
      if (payout === undefined) throw new Error("Missing payout fixture");
      await command({ kind: "payout", entryId: entry.id, payout });
    }
    await command({ kind: "finish" });
    const completedId = hunt.id;
    hunt = await create("Next collection");
    await command({
      kind: "add",
      entry: { game, currency: "USD", stake: "2", badge: { kind: "none" }, note: "" },
    });
    expect(hunt.entries[0]?.forecast).toMatchObject({
      kind: "history",
      expectedX: "50.00000000",
      samples: 2,
    });
    await command({
      kind: "add",
      entry: { game, currency: "USD", stake: "1", badge: { kind: "super" }, note: "" },
    });
    expect(hunt.entries[1]?.forecast).toMatchObject({
      kind: "history",
      expectedX: "1000.00000000",
      samples: 1,
    });
    const context = bonusGameContextSchema.parse(
      await (
        await app.request("/api/hunts/game-context?game=Fixture%20Slot&provider=Fixture")
      ).json(),
    );
    expect(context.reports[0]?.summary).toMatchObject({
      betCount: 1,
      wagered: "2.0000",
      returned: "300.0000",
      maxMultiplier: 150,
    });
    const catalog = playedGamesSchema.parse(
      await (await app.request("/api/hunts/played-games?query=Fixture")).json(),
    );
    expect(catalog.games).toHaveLength(1);
    actor = member("history.read");
    expect((await app.request("/api/hunts")).status).toBe(403);
    expect(
      (await app.request("/api/hunts/game-context?game=Fixture%20Slot&provider=Fixture")).status,
    ).toBe(403);
    actor = member("hunts");
    const delegated = bonusHuntPageSchema.parse(await (await app.request("/api/hunts")).json());
    expect(delegated.canEdit).toBe(true);
    expect(delegated.items.map((item) => item.id)).toContain(completedId);
  } finally {
    database.close();
  }
});

it("pins hunt FX across cache revisions and retains native bonuses when rates are unavailable", async () => {
  const database = createLocalLedger(":memory:");
  const now = "2026-09-19T12:00:00.000Z";
  const quote = FxQuote.schema.parse({
    provider: "BCRA",
    currency: "ARS",
    date: "2026-09-18",
    usdRate: "1000",
    fetchedAt: now,
  });
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: {
      load: async () =>
        LedgerResult.error("fx_unavailable", "Reference service offline; native bonus saved."),
    },
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    now: () => new Date(now),
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  try {
    let hunt = bonusHuntSchema.parse(
      await (
        await post(
          "/api/hunts",
          JSON.stringify({
            title: "Pinned FX",
            currency: "ARS",
            startTarget: "2000",
            date: "2026-09-19",
            fallbackExpectedX: "100",
          }),
        )
      ).json(),
    );
    const entry = {
      game: {
        key: "test",
        source: "manual",
        title: "USD bonus",
        provider: "Fixture",
        imageUrl: null,
      },
      currency: "USD",
      stake: "0.2",
      badge: { kind: "none" },
      note: "",
    };
    const send = async (command: string) => {
      const response = await post(
        `/api/hunts/${hunt.id}/commands`,
        `{"revision":${hunt.revision},"command":${command}}`,
      );
      expect(response.status).toBe(200);
      const parsed = bonusHuntMutationSchema.parse(await response.json());
      hunt = parsed.hunt;
      return parsed;
    };
    const offline = await send(JSON.stringify({ kind: "add", entry }));
    expect(offline.warning?.code).toBe("fx_unavailable");
    expect(hunt.entries).toHaveLength(1);
    expect(BonusHuntReport.build(hunt).winnings).toBeNull();
    await database.fx.saveQuotes([quote]);
    await send(JSON.stringify({ kind: "rates" }));
    expect(hunt.fx.quotes[0]?.usdRate).toBe("1000");
    await send(JSON.stringify({ kind: "add", entry }));
    expect(hunt.fx.quotes[0]?.usdRate).toBe("1000");
    await database.fx.saveQuotes([{ ...quote, usdRate: "2000" }]);
    await send(JSON.stringify({ kind: "add", entry }));
    expect(hunt.fx.quotes[0]?.usdRate).toBe("1000");
    expect(BonusHuntReport.build(hunt).rows.map((row) => row.stake)).toEqual(["200", "200", "200"]);
    const badOrder = await post(
      `/api/hunts/${hunt.id}/commands`,
      JSON.stringify({ revision: hunt.revision, command: { kind: "order", entryIds: [] } }),
    );
    expect(badOrder.status).toBe(400);
  } finally {
    database.close();
  }
});

it("persists the collection/opening lifecycle, zero payouts, and revision conflicts", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-19T12:00:00.000Z"),
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  try {
    const created = await post(
      "/api/hunts",
      JSON.stringify({
        title: "Zero still counts",
        currency: "USD",
        startTarget: "100",
        date: "2026-09-19",
        fallbackExpectedX: "100",
      }),
    );
    const hunt = bonusHuntSchema.parse(await created.json());
    const url = `/api/hunts/${hunt.id}/commands`;
    const add = {
      kind: "add",
      entry: {
        game: {
          key: "manual",
          source: "manual",
          title: "Fixture Slot",
          provider: "Fixture",
          imageUrl: null,
        },
        currency: "USD",
        stake: "1",
        badge: { kind: "super" },
        note: "Five saved spins",
      },
    };
    const added = await post(url, JSON.stringify({ revision: 0, command: add }));
    expect(added.status).toBe(200);
    const saved = await database.ledger.hunts.read("owner", hunt.id);
    if (!saved.ok) throw new Error(saved.error.message);
    const entry = saved.value.entries[0];
    if (!entry) throw new Error("Expected collected bonus");
    expect(entry.result.kind).toBe("unopened");
    expect((await post(url, JSON.stringify({ revision: 0, command: add }))).status).toBe(409);
    expect(
      (await post(url, JSON.stringify({ revision: 1, command: { kind: "start" } }))).status,
    ).toBe(200);
    expect(
      (await post(url, JSON.stringify({ revision: 2, command: { kind: "finish" } }))).status,
    ).toBe(400);
    expect(
      (
        await post(
          url,
          JSON.stringify({
            revision: 2,
            command: { kind: "payout", entryId: entry.id, payout: "" },
          }),
        )
      ).status,
    ).toBe(400);
    expect(
      (
        await post(
          url,
          JSON.stringify({
            revision: 2,
            command: { kind: "payout", entryId: entry.id, payout: "0" },
          }),
        )
      ).status,
    ).toBe(200);
    expect(
      (await post(url, JSON.stringify({ revision: 3, command: { kind: "finish" } }))).status,
    ).toBe(200);
    const final = bonusHuntSchema.parse(await (await app.request(`/api/hunts/${hunt.id}`)).json());
    expect(final.phase.kind).toBe("completed");
    expect(final.entries[0]?.result).toMatchObject({ kind: "opened", payoutUnits: 0 });
    expect(final.revision).toBe(4);
    const foreign = await database.ledger.hunts.read("other-owner", hunt.id);
    expect(foreign.ok).toBe(false);
  } finally {
    database.close();
  }
});

it("caches public catalog metadata, preserves it on refresh failure, and uses verified game details", async () => {
  const database = createLocalLedger(":memory:");
  let offline = false;
  let gameRequests = 0;
  const verifiedGame = bonusGameSchema.parse({
    key: "rainbet:12",
    source: "catalog",
    title: "Verified Slot",
    provider: "Provider",
    imageUrl: null,
  });
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline") },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-19T12:00:00.000Z"),
    catalogSource: {
      index: async () =>
        offline
          ? LedgerResult.error("catalog_unavailable", "Catalog offline")
          : LedgerResult.ok(["provider-verified-slot"]),
      game: async () => {
        gameRequests += 1;
        return LedgerResult.ok(verifiedGame);
      },
    },
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  try {
    expect((await post("/api/hunts/catalog/refresh", "{}")).status).toBe(200);
    const resolved = await post(
      "/api/hunts/catalog/resolve",
      JSON.stringify({ slug: "provider-verified-slot" }),
    );
    expect(bonusGameSchema.parse(await resolved.json())).toEqual(verifiedGame);
    await post("/api/hunts/catalog/resolve", JSON.stringify({ slug: "provider-verified-slot" }));
    expect(gameRequests).toBe(1);
    offline = true;
    expect((await post("/api/hunts/catalog/refresh", "{}")).status).toBe(503);
    const catalog = gameCatalogSearchSchema.parse(
      await (await app.request("/api/hunts/catalog?query=Verified")).json(),
    );
    expect(catalog.items[0]?.game).toEqual(verifiedGame);
    expect(catalog.catalogSize).toBe(1);
    const irrelevant = gameCatalogSearchSchema.parse(
      await (await app.request("/api/hunts/catalog?query=catalog")).json(),
    );
    expect(irrelevant.total).toBe(0);
    const hunt = bonusHuntSchema.parse(
      await (
        await post(
          "/api/hunts",
          JSON.stringify({
            title: "Canonical game",
            currency: "USD",
            startTarget: "100",
            date: "2026-09-19",
            fallbackExpectedX: null,
          }),
        )
      ).json(),
    );
    const add = await post(
      `/api/hunts/${hunt.id}/commands`,
      JSON.stringify({
        revision: 0,
        command: {
          kind: "add",
          entry: {
            game: { ...verifiedGame, title: "Forged title", provider: "Wrong provider" },
            currency: "USD",
            stake: "1",
            badge: { kind: "none" },
            note: "",
          },
        },
      }),
    );
    expect(add.status).toBe(200);
    const updated = bonusHuntMutationSchema.parse(await add.json());
    expect(updated.hunt.entries[0]?.game).toEqual(verifiedGame);
  } finally {
    database.close();
  }
});

it("serves formatted history rows and live stake/payout previews for the desktop client", async () => {
  const database = createLocalLedger(":memory:");
  const now = "2026-09-19T12:00:00.000Z";
  await database.fx.saveQuotes([
    FxQuote.schema.parse({
      provider: "BCRA",
      currency: "ARS",
      date: "2026-09-18",
      usdRate: "1000",
      fetchedAt: now,
    }),
  ]);
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    now: () => new Date(now),
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  try {
    const hunt = bonusHuntSchema.parse(
      await (
        await post(
          "/api/hunts",
          JSON.stringify({
            title: "Previewed",
            currency: "USD",
            startTarget: "100",
            date: "2026-09-19",
            fallbackExpectedX: "100",
          }),
        )
      ).json(),
    );
    const added = bonusHuntMutationSchema.parse(
      await (
        await post(
          `/api/hunts/${hunt.id}/commands`,
          JSON.stringify({
            revision: hunt.revision,
            command: {
              kind: "add",
              entry: {
                game: { key: "g", source: "manual", title: "Game", provider: "P", imageUrl: null },
                currency: "ARS",
                stake: "400",
                badge: { kind: "none" },
                note: "",
              },
            },
          }),
        )
      ).json(),
    );
    const entryId = added.hunt.entries[0]?.id ?? "";

    const history = await app.request("/api/hunts/history?page=1");
    expect(history.status).toBe(200);
    expect(bonusHuntHistoryViewSchema.parse(await history.json())).toMatchObject({
      activeId: hunt.id,
      total: 1,
      pages: 1,
      items: [{ id: hunt.id, status: "collecting", opened: "0 / 1", startCost: "$100.00" }],
    });

    const stake = await app.request(
      `/api/hunts/${hunt.id}/preview?kind=stake&currency=ARS&amount=400`,
    );
    expect(await stake.json()).toEqual({ multiplier: null, conversion: "$0.40 · saved hunt rate" });
    const payout = await app.request(
      `/api/hunts/${hunt.id}/preview?kind=payout&entryId=${entryId}&amount=12000`,
    );
    expect(await payout.json()).toEqual({
      multiplier: "30.00×",
      conversion: "$12.00 at the saved hunt rate",
    });
    const invalid = await app.request(`/api/hunts/${hunt.id}/preview?kind=stake`);
    expect(invalid.status).toBe(400);
  } finally {
    database.close();
  }
});
