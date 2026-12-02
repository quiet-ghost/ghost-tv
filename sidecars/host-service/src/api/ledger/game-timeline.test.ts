import { expect, it } from "bun:test";
import { createLedgerApi } from "../ledger-api";
import { createLocalLedger } from "../../storage/local-ledger";
import { LedgerActor, LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { RainbetCsv } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import { ledgerReportSchema } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { gameTimelineSchema } from "@ghost-stream/domain/ledger/game-timeline.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

it("reports exact running game results, preserves zoom prefixes, and applies the history grant and settlement boundaries", async () => {
  const database = createLocalLedger(":memory:");
  const dependencies = {
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    now: () => new Date("2026-09-18T12:00:00.000Z"),
  };
  const app = createLedgerApi({
    ...dependencies,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
  });
  const csv = [
    "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At",
    "c,Slot,Hacksaw,1000,3,3000,ARS,complete,2026/09/16 10:00:00,2026/09/16 10:00:01",
    "b,Slot,Hacksaw,9,0,0,USD,complete,2026/09/03 10:00:01,2026/09/03 10:00:02",
    "a,Slot,Hacksaw,1,2,2,USD,complete,2026/09/03 10:00:00,2026/09/03 10:00:01",
    "pending,Slot,Hacksaw,100,0,0,USD,pending,2026/09/16 11:00:00,2026/09/16 11:00:00",
    "rollback,Slot,Hacksaw,100,0,0,USD,rollback,2026/09/16 11:01:00,2026/09/16 11:01:01",
    "other,Other Slot,Hacksaw,1,100,100,USD,complete,2026/09/16 12:00:00,2026/09/16 12:00:01",
    "provider,Slot,Other Provider,1,100,100,USD,complete,2026/09/16 12:00:00,2026/09/16 12:00:01",
  ].join("\n");
  try {
    const parsed = RainbetCsv.parse(csv);
    if (!parsed.ok) throw new Error(parsed.error.message);
    const imported = await database.ledger.importBets(
      LedgerProfile.ownerId("owner"),
      parsed.value,
      {
        filename: "timeline.csv",
        hash: "timeline",
        importedAt: dependencies.now().toISOString(),
      },
    );
    if (!imported.ok) throw new Error(imported.error.message);
    const saved = await database.fx.saveQuotes([
      FxQuote.schema.parse({
        provider: "BCRA",
        currency: "ARS",
        date: "2026-09-16",
        usdRate: "1000",
        fetchedAt: dependencies.now().toISOString(),
      }),
      FxQuote.schema.parse({
        provider: "BCRA",
        currency: "ARS",
        date: "2026-09-17",
        usdRate: "2000",
        fetchedAt: dependencies.now().toISOString(),
      }),
    ]);
    if (!saved.ok) throw new Error(saved.error.message);
    const query = "profile=owner&game=Slot&provider=Hacksaw&currency=USD";
    const response = await app.request(`/api/game-timeline?${query}`);
    expect(response.status).toBe(200);
    const timeline = gameTimelineSchema.parse(await response.json());
    expect(timeline.totalBets).toBe(3);
    expect(timeline.points.map((point) => point.betId)).toEqual(["a", "b", "c"]);
    expect(timeline.points[0]).toMatchObject({
      sequence: 1,
      betPnl: "1.0000",
      runningPnl: "1.0000",
      runningRtp: 200,
      netReturnPercent: 100,
    });
    expect(timeline.points[1]).toMatchObject({
      sequence: 2,
      betPnl: "-9.0000",
      runningPnl: "-8.0000",
      runningRtp: 20,
      netReturnPercent: -80,
    });
    const summary = ledgerReportSchema.parse(
      await (await app.request(`/api/report?${query}`)).json(),
    );
    if (summary.summary.rtp === null)
      throw new Error("This fixture has completed turnover and must have an RTP.");
    expect(timeline.points[2]?.runningPnl).toBe(summary.summary.pnl);
    expect(timeline.points[2]?.runningRtp).toBe(summary.summary.rtp);
    const zoom = gameTimelineSchema.parse(
      await (await app.request(`/api/game-timeline?${query}&fromBet=2&toBet=3`)).json(),
    );
    expect(zoom.points.map((point) => point.sequence)).toEqual([2, 3]);
    expect(zoom.points[0]?.runningPnl).toBe("-8.0000");
    const dated = gameTimelineSchema.parse(
      await (await app.request(`/api/game-timeline?${query}&from=2026-09-16`)).json(),
    );
    expect(dated.points[0]).toMatchObject({
      sequence: 1,
      betId: "c",
      runningPnl: "2.0000",
      runningRtp: 300,
    });
    expect((await app.request(`/api/game-timeline?${query}&fromBet=4`)).status).toBe(400);
    const ars = gameTimelineSchema.parse(
      await (
        await app.request(`/api/game-timeline?${query.replace("currency=USD", "currency=ARS")}`)
      ).json(),
    );
    expect(ars.points[1]).toMatchObject({
      runningPnl: "-16000.0000",
      runningRtp: 20,
      netReturnPercent: -80,
    });
    expect(
      (await app.request(`/api/game-timeline?${query.replace("profile=owner", "profile=ghost")}`))
        .status,
    ).toBe(400);
    expect((await app.request("/api/game-timeline?profile=owner")).status).toBe(400);
    let actor = member();
    const delegated = createLedgerApi({
      ...dependencies,
      resolveActor: async () => LedgerResult.ok(actor),
    });
    expect((await delegated.request(`/api/game-timeline?${query}`)).status).toBe(403);
    actor = member("history.read");
    expect((await delegated.request(`/api/game-timeline?${query}`)).status).toBe(200);
  } finally {
    database.close();
  }
});
