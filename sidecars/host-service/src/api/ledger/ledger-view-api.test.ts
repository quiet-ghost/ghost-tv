import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";
import {
  ledgerCurrencyTotalsViewSchema,
  ledgerGameExportSchema,
  ledgerGameTimelineViewSchema,
  ledgerHistoryViewSchema,
  ledgerReportViewSchema,
} from "@ghost-stream/domain/ledger/ledger-view.ts";

const csv = [
  "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At",
  "a,Gates,Pragmatic,1.00,0,0,USD,complete,2026/09/16 10:00:00,2026/09/16 10:00:00",
  "b,Gates,Pragmatic,1.00,3,3.00,USD,complete,2026/09/17 10:00:00,2026/09/17 10:00:00",
].join("\n");

it("serves the report and history formatted for display, behind history.read", async () => {
  const database = createLocalLedger(":memory:");
  let actor: LedgerActor = LedgerActor.owner;
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    now: () => new Date("2026-09-18T12:00:00Z"),
    resolveActor: async () => LedgerResult.ok(actor),
    fxSource: { load: async () => LedgerResult.ok([]) },
  });
  try {
    const body = new FormData();
    body.set("profile", "owner");
    body.set("kind", "bets");
    body.set("file", new File([csv], "bets.csv"));
    expect((await app.request("/api/imports", { method: "POST", body })).status).toBe(200);

    const report = ledgerReportViewSchema.parse(
      await (await app.request("/api/report/view?profile=owner")).json(),
    );
    expect(report.summary).toMatchObject({ bets: "2", wagered: "$2.00", pnl: "$1.00" });
    expect(report.series.map((point) => point.cumulativeValue)).toEqual([-1, 1]);
    expect(report.series.map((point) => [point.pnl, point.rtp])).toEqual([
      ["−$1.00", "0.00%"],
      ["$2.00", "300.00%"],
    ]);
    expect(report.axes.daily).toMatchObject({ lowLabel: "−$1.00", highLabel: "$2.00" });

    // A provider alone narrows the report, without choosing a game.
    const provider = async (name: string) =>
      ledgerReportViewSchema.parse(
        await (await app.request(`/api/report/view?profile=owner&provider=${name}`)).json(),
      ).summary.bets;
    expect([await provider("Pragmatic"), await provider("Hacksaw")]).toEqual(["2", "0"]);
    expect(report.games).toEqual([
      expect.objectContaining({
        formKey: "small-sample",
        ranks: expect.objectContaining({ pnl: 0 }),
      }),
    ]);

    const exported = ledgerGameExportSchema.parse(
      await (
        await app.request("/api/report/games/export?profile=owner&form=all&sort=game&direction=asc")
      ).json(),
    );
    expect(exported.fileName).toBe("rainbet-games-USD-native.csv");
    expect(exported.csv.split("\r\n")[1]).toStartWith(
      "Gates,Pragmatic,USD,native,2,2.0000,3.0000,1.0000,",
    );
    const hotOnly = ledgerGameExportSchema.parse(
      await (await app.request("/api/report/games/export?profile=owner&form=hot")).json(),
    );
    expect(hotOnly.csv.trimEnd().split("\r\n")).toHaveLength(1);
    expect((await app.request("/api/report/games/export?profile=owner&sort=nope")).status).toBe(
      400,
    );

    const history = ledgerHistoryViewSchema.parse(
      await (await app.request("/api/history/view?profile=owner&sort=date&direction=asc")).json(),
    );
    expect(history.rows.map((row) => row.payout)).toEqual(["$0.00", "$3.00"]);

    const timeline = ledgerGameTimelineViewSchema.parse(
      await (
        await app.request("/api/game-timeline/view?profile=owner&game=Gates&provider=Pragmatic")
      ).json(),
    );
    expect(timeline).toMatchObject({ totalBets: 2, range: "Bets 1–2 of 2." });
    expect(timeline.last).toMatchObject({ runningPnl: "$1.00", runningRtp: "150.00%" });
    const zoomed = ledgerGameTimelineViewSchema.parse(
      await (
        await app.request(
          "/api/game-timeline/view?profile=owner&game=Gates&provider=Pragmatic&fromBet=2&toBet=2",
        )
      ).json(),
    );
    expect(zoomed.points.map((point) => point.sequence)).toEqual([2]);
    expect((await app.request("/api/game-timeline/view?profile=owner&game=Gates")).status).toBe(
      400,
    );

    const currencies = ledgerCurrencyTotalsViewSchema.parse(
      await (await app.request("/api/currencies/view?profile=owner&sourceCurrency=ARS")).json(),
    );
    expect(currencies.currencies).toEqual([
      expect.objectContaining({ currency: "USD", records: "2", pnl: "$1.00", rtp: "150.00%" }),
    ]);

    actor = LedgerActor.member(twitchUserIdSchema.parse("2002"), ["calls"]);
    expect((await app.request("/api/history/view?profile=owner")).status).toBe(403);
    expect(
      (await app.request("/api/game-timeline/view?profile=owner&game=Gates&provider=Pragmatic"))
        .status,
    ).toBe(403);
    expect((await app.request("/api/currencies/view?profile=owner")).status).toBe(403);
    expect((await app.request("/api/report/games/export?profile=owner")).status).toBe(403);
  } finally {
    database.close();
  }
});
