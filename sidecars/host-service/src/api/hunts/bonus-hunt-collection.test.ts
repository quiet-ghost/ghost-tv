import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { bonusHuntSchema, bonusHuntMutationSchema } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { BonusHuntCommandInput } from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import { BonusHuntReport } from "@ghost-stream/domain/hunts/bonus-hunt-report.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("returns to collection without losing payouts and resumes the pending bonus after adding and reordering", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(member("hunts")),
    now: () => new Date("2026-09-20T12:00:00Z"),
  });
  const post = (path: string, body: string) =>
    app.request(path, { method: "POST", headers: { "Content-Type": "application/json" }, body });
  try {
    let hunt = bonusHuntSchema.parse(
      await (
        await post(
          "/api/hunts",
          JSON.stringify({
            title: "Keep collecting",
            currency: "USD",
            startTarget: "100",
            date: "2026-09-20",
            fallbackExpectedX: "100",
          }),
        )
      ).json(),
    );
    const command = async (value: BonusHuntCommandInput) => {
      const response = await post(
        `/api/hunts/${hunt.id}/commands`,
        JSON.stringify({ revision: hunt.revision, command: value }),
      );
      expect(response.status).toBe(200);
      hunt = bonusHuntMutationSchema.parse(await response.json()).hunt;
    };
    const add = (title: string, stake: string) =>
      command({
        kind: "add",
        entry: {
          game: { key: title, title, provider: "Fixture", source: "manual", imageUrl: null },
          currency: "USD",
          stake,
          badge: { kind: "none" },
          note: "Saved note",
        },
      });
    await add("A", "1");
    await add("B", "2");
    await add("C", "3");
    const [a, b, c] = hunt.entries;
    if (!a || !b || !c) throw new Error("Missing collection fixtures");
    await command({ kind: "start" });
    await command({ kind: "payout", entryId: a.id, payout: "0" });
    await command({ kind: "select", entryId: c.id });
    await command({ kind: "collect" });
    hunt = bonusHuntSchema.parse(await (await app.request(`/api/hunts/${hunt.id}`)).json());
    expect(hunt.phase).toEqual({ kind: "collecting", resumeEntryId: c.id });
    expect(hunt.lastResultEntryId).toBe(a.id);
    expect(hunt.entries.find((entry) => entry.id === a.id)?.result).toMatchObject({
      kind: "opened",
      payoutUnits: 0,
    });
    await add("D", "4");
    const d = hunt.entries.at(-1);
    if (!d) throw new Error("New collected bonus was not saved");
    await command({ kind: "order", entryIds: [d.id, c.id, b.id, a.id] });
    await command({ kind: "start" });
    expect(hunt.phase).toEqual({ kind: "opening", currentEntryId: c.id });
    await command({ kind: "payout", entryId: c.id, payout: "30" });
    await command({ kind: "collect" });
    expect(hunt.phase).toEqual({ kind: "collecting", resumeEntryId: b.id });
    await command({ kind: "remove", entryId: b.id });
    expect(hunt.phase).toEqual({ kind: "collecting", resumeEntryId: null });
    await command({ kind: "start" });
    expect(hunt.phase).toEqual({ kind: "opening", currentEntryId: d.id });
    await command({ kind: "payout", entryId: d.id, payout: "40" });
    await command({ kind: "collect" });
    expect(hunt.phase).toEqual({ kind: "collecting", resumeEntryId: null });
    await add("E", "5");
    const e = hunt.entries.at(-1);
    if (!e) throw new Error("Missing second collection bonus");
    await command({ kind: "start" });
    expect(hunt.phase).toEqual({ kind: "opening", currentEntryId: e.id });
    await command({ kind: "payout", entryId: e.id, payout: "0" });
    await command({ kind: "finish" });
    expect(BonusHuntReport.build(hunt)).toMatchObject({
      opened: 4,
      remaining: 0,
      winnings: "70.0000",
    });
    expect(hunt.fx).toEqual({ asOf: "2026-09-20", quotes: [] });
    expect(hunt.entries.every((entry) => entry.note === "Saved note")).toBe(true);
    expect(
      (
        await post(
          `/api/hunts/${hunt.id}/commands`,
          JSON.stringify({ revision: hunt.revision, command: { kind: "collect" } }),
        )
      ).status,
    ).toBe(400);
  } finally {
    database.close();
  }
});
