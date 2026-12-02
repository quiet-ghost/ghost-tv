import { expect, it } from "bun:test";
import { WalletReport } from "./wallet-report";
import { WalletLedger, walletSettingsSchema, walletWorkspaceSchema } from "./wallet-ledger";

it("preserves legacy balance snapshots and leaves newly imported currencies unknown until explicitly supplied", () => {
  const settings = walletSettingsSchema.parse({
    ...WalletLedger.defaults(),
    withdrawals: { kind: "none-through", date: "2026-09-18" },
    balances: {
      from: "2026-09-01",
      to: "2026-09-18",
      opening: { USD: "0", ARS: "0", JPY: "0" },
      closing: { USD: "100", ARS: "0", JPY: "0" },
      completeCoverage: true,
    },
  });
  const deposit = {
    id: "usd",
    kind: "deposit",
    type: "deposit",
    status: "complete",
    amount: "100",
    currency: "USD",
    updatedAt: "2026-09-16 12:00:00",
    transfer: { kind: "transfer", method: "gift_card", external: null },
  };
  const workspace = walletWorkspaceSchema.parse({ records: [deposit], settings, imports: [] });
  const before = WalletReport.build(workspace, [], []);
  expect(before.balanceReady).toBe(true);
  const expanded = walletWorkspaceSchema.parse({
    ...workspace,
    records: [deposit, { ...deposit, id: "eur", currency: "EUR", amount: "20" }],
  });
  const after = WalletReport.build(expanded, [], []);
  expect(after.balanceReady).toBe(false);
  expect(after.usd.kind).toBe("unavailable");
  expect(after.native.find((row) => row.currency === "EUR")).toMatchObject({
    deposits: "20",
    balanceResult: null,
  });
  expect(after.workspace.settings.balances?.opening.EUR).toBeUndefined();
  expect(after.native.some((row) => row.currency === "GBP")).toBe(false);
  if (!settings.balances) throw new Error("Fixture requires balance snapshots.");
  const confirmed = walletWorkspaceSchema.parse({
    ...expanded,
    settings: {
      ...settings,
      balances: {
        ...settings.balances,
        opening: { ...settings.balances.opening, EUR: "0" },
        closing: { ...settings.balances.closing, EUR: "20" },
      },
    },
  });
  const complete = WalletReport.build(confirmed, [], []);
  expect(complete.balanceReady).toBe(true);
  expect(complete.native.find((row) => row.currency === "EUR")?.balanceResult).toBe("0");
});

const parseBalanceFixture = (
  opening: { USD?: string; EUR?: string; BTC?: string },
  closing: { USD?: string; EUR?: string; BTC?: string },
) =>
  walletSettingsSchema.safeParse({
    ...WalletLedger.defaults(),
    balances: { from: "2026-09-01", to: "2026-09-18", opening, closing, completeCoverage: false },
  });
it("requires paired nonempty balance snapshots and rejects currencies outside the wallet list", () => {
  expect(parseBalanceFixture({}, {}).success).toBe(false);
  expect(parseBalanceFixture({ EUR: "0" }, {}).success).toBe(false);
  expect(parseBalanceFixture({ EUR: "0" }, { EUR: "1.00000001" }).success).toBe(true);
  expect(parseBalanceFixture({ BTC: "0" }, { BTC: "1" }).success).toBe(false);
});
