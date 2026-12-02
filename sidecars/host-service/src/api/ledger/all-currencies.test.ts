import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { currencySchema } from "@ghost-stream/domain/bet-money.ts";
import {
  assignedImportSchema,
  currencyBreakdownSchema,
} from "@ghost-stream/domain/ledger/profile-report.ts";
import { historyPageSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";
import { ledgerReportSchema } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { FxQuote } from "@ghost-stream/domain/fx/fx-report.ts";
import { FxProvider } from "@ghost-stream/domain/fx/fx-provider.ts";
import { walletReportSchema } from "@ghost-stream/domain/wallet/wallet-report.ts";

const screenshotCurrencies = [
  "ARS",
  "AUD",
  "BRL",
  "CAD",
  "CHF",
  "CNY",
  "DKK",
  "EUR",
  "GBP",
  "HKD",
  "JPY",
  "MXN",
  "PHP",
  "RUB",
  "SEK",
  "SGD",
  "TRY",
  "USD",
] as const;
const now = () => new Date("2026-09-18T12:00:00Z");
const header = "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At";
function upload(csv: string, kind: "bets" | "deposit" | "withdrawal" | "reward") {
  const body = new FormData();
  body.set("profile", "owner");
  body.set("file", new File([csv], `${kind}.csv`));
  body.set("kind", kind);
  return { method: "POST", body };
}

it("imports every screenshot currency into real SQLite, keeps native access without FX, and preserves display-invariant counts/RTP", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    now,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    fxSource: { load: async () => LedgerResult.ok([]) },
  });
  try {
    const csv = [
      header,
      ...screenshotCurrencies.map(
        (currency) =>
          `bet-${currency},Slot,Provider,2,2,4,${currency},complete,2026/09/16 12:00:00,2026/09/16 12:00:01`,
      ),
    ].join("\n");
    const imported = await app.request("/api/imports", upload(csv, "bets"));
    expect(imported.status).toBe(200);
    expect(assignedImportSchema.parse(await imported.json()).summary.inserted).toBe(18);
    const repeat = await app.request("/api/imports/preview", upload(csv, "bets"));
    expect(assignedImportSchema.parse(await repeat.json()).summary.unchanged).toBe(18);
    expect((await app.request("/api/report?profile=owner")).status).toBe(422);
    const native = currencyBreakdownSchema.parse(
      await (await app.request("/api/currencies?profile=owner")).json(),
    );
    expect(native.currencies).toHaveLength(18);
    for (const row of native.currencies)
      expect(row.summary).toMatchObject({ wagered: "2.0000", returned: "4.0000", rtp: 200 });
    for (const currency of screenshotCurrencies) {
      const history = historyPageSchema.parse(
        await (await app.request(`/api/history?profile=owner&sourceCurrency=${currency}`)).json(),
      );
      expect(history.total).toBe(1);
      expect(history.rows[0]?.currency).toBe(currency);
    }
    expect((await app.request("/api/history?profile=owner&sourceCurrency=BTC")).status).toBe(400);
    const quotes = currencySchema.options
      .filter((currency) => currency !== "USD")
      .map((currency) =>
        FxQuote.schema.parse({
          provider: FxProvider.forCurrency(currency),
          currency,
          usdRate: "2",
          date: "2026-09-16",
          fetchedAt: now().toISOString(),
        }),
      );
    expect((await database.fx.saveQuotes(quotes)).ok).toBe(true);
    for (const currency of screenshotCurrencies) {
      const report = ledgerReportSchema.parse(
        await (await app.request(`/api/report?profile=owner&currency=${currency}`)).json(),
      );
      expect(report.coverage.records).toBe(18);
      expect(report.summary.rtp).toBe(200);
      expect(report.summary.wagered).toBe(currency === "USD" ? "19.0000" : "38.0000");
      expect(report.valuation.kind === "reference" && report.valuation.providers).toEqual([
        "BCRA",
        "ECB",
      ]);
    }
    for (const kind of ["deposit", "withdrawal", "reward"] as const) {
      const reward = kind === "reward";
      const walletCsv = [
        reward
          ? "ID,Status,Type,Amount,Currency,Updated At"
          : "ID,Status,Type,Method,Amount,Currency,External Amount,External Currency,Updated At",
        ...screenshotCurrencies.map((currency) =>
          reward
            ? `${kind}-${currency},complete,rakeback,0.12345678,${currency},2026/09/16 12:00:00`
            : `${kind}-${currency},complete,${kind},crypto,0.12345678,${currency},0.00000001,BTC,2026/09/16 12:00:00`,
        ),
      ].join("\n");
      expect((await app.request("/api/wallet/imports", upload(walletCsv, kind))).status).toBe(200);
    }
    const wallet = walletReportSchema.parse(
      await (await app.request("/api/wallet?profile=owner")).json(),
    );
    expect(wallet.workspace.records).toHaveLength(54);
    expect(wallet.native).toHaveLength(18);
    for (const row of wallet.native)
      expect(row).toMatchObject({
        deposits: "0.12345678",
        withdrawals: "0.12345678",
        rewards: "0.12345678",
      });
    expect((await app.request("/api/history?profile=membera")).status).toBe(400);
  } finally {
    database.close();
  }
});
