import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { createLedgerApi } from "../ledger-api";
import { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import {
  WalletLedger,
  walletImportHistorySchema,
  walletSettingsSchema,
} from "@ghost-stream/domain/wallet/wallet-ledger.ts";
import { walletReportSchema } from "@ghost-stream/domain/wallet/wallet-report.ts";
import { walletViewSchema } from "@ghost-stream/domain/wallet/wallet-view.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

const transferHeader =
  "ID,Status,Type,Method,Amount,Currency,External Amount,External Currency,Updated At";
const rewardHeader = "ID,Status,Type,Amount,Currency,Updated At";
function upload(kind: string, csv: string, profile = "owner") {
  const body = new FormData();
  body.set("profile", profile);
  body.set("kind", kind);
  body.set("file", new File([csv], `${kind}.csv`));
  return { method: "POST", body };
}
function setup(actor: LedgerActor = LedgerActor.owner) {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-09-16T12:00:00Z"),
    fxSource: { load: async () => LedgerResult.ok([]) },
  });
  return { database, app };
}

it("reads wallet import counts and audit entries without bet aggregation or FX", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: {
      ...database.ledger,
      reportRows: async () =>
        LedgerResult.error("storage_unavailable", "Bet reporting unavailable"),
    },
    fx: {
      ...database.fx,
      readQuotes: async () => LedgerResult.error("storage_unavailable", "FX cache unavailable"),
    },
    fxSource: { load: async () => LedgerResult.ok([]) },
    resolveActor: async () => LedgerResult.ok(member("imports")),
    now: () => new Date("2026-09-20T00:00:00Z"),
  });
  try {
    const saved = await app.request(
      "/api/wallet/imports",
      upload("reward", `${rewardHeader}\nr1,complete,rakeback,1,USD,2026/09/01 12:00:00`),
    );
    expect(saved.status).toBe(200);
    const response = await app.request("/api/wallet/imports?profile=owner");
    expect(response.status).toBe(200);
    const history = walletImportHistorySchema.parse(await response.json());
    expect(history.counts).toEqual({ deposit: 0, withdrawal: 0, reward: 1 });
    expect(history.imports).toHaveLength(1);
    expect((await app.request("/api/wallet/imports?profile=membera")).status).toBe(400);
  } finally {
    database.close();
  }
});

it("wallet preview is read-only; imports deduplicate and count only the RB side", async () => {
  const { database, app } = setup();
  try {
    const csv = `${transferHeader}\nd1,complete,deposit,crypto,100.00000000,USD,0.01234567,ETH,2026/09/01 12:00:00`;
    expect((await app.request("/api/wallet/preview", upload("deposit", csv))).status).toBe(200);
    const read = async (profile = "owner") =>
      walletReportSchema.parse(await (await app.request(`/api/wallet?profile=${profile}`)).json());
    expect((await read()).workspace.records).toHaveLength(0);
    for (let count = 0; count < 2; count++)
      expect((await app.request("/api/wallet/imports", upload("deposit", csv))).status).toBe(200);
    const report = await read();
    expect(report.workspace.records).toHaveLength(1);
    expect(report.workspace.imports).toHaveLength(1);
    expect(report.workspace.records[0]?.transfer).toMatchObject({
      external: { amount: "0.01234567", currency: "ETH" },
    });
    expect(report.native.find((row) => row.currency === "USD")?.deposits).toBe("100");
    expect(report.balanceReady).toBe(false);
  } finally {
    database.close();
  }
});

it("wallet merges newer revisions, ignores stale ones, and rejects same-time conflicts atomically", async () => {
  const { database, app } = setup();
  try {
    const first = `${rewardHeader}\nr1,complete,rakeback,1.00000001,USD,2026/09/01 12:00:00`;
    const next = first.replace("1.00000001", "2.00000001").replace("12:00:00", "13:00:00");
    for (const csv of [first, next, first])
      expect((await app.request("/api/wallet/imports", upload("reward", csv))).status).toBe(200);
    const conflict =
      next.replace("2.00000001", "9") + "\nr2,complete,rakeback,5,USD,2026/09/01 13:00:00";
    expect((await app.request("/api/wallet/imports", upload("reward", conflict))).status).toBe(409);
    const report = walletReportSchema.parse(
      await (await app.request("/api/wallet?profile=owner")).json(),
    );
    expect(report.workspace.records).toHaveLength(1);
    expect(report.native.find((row) => row.currency === "USD")?.rewards).toBe("2.00000001");
    expect(report.native.find((row) => row.currency === "USD")?.rewardsInclusive).toBeNull();
  } finally {
    database.close();
  }
});

it("balance-based results include rewards once and require explicit transfer coverage", async () => {
  const { database, app } = setup();
  try {
    await app.request(
      "/api/wallet/imports",
      upload(
        "deposit",
        `${transferHeader}\nd1,complete,deposit,gift_card,100,USD,,,2026/09/01 12:00:00`,
      ),
    );
    await app.request(
      "/api/wallet/imports",
      upload("reward", `${rewardHeader}\nr1,complete,rakeback,5,USD,2026/09/01 12:01:00`),
    );
    const settings = {
      withdrawals: { kind: "none-through", date: "2026-09-16" },
      rewardsAreCash: true,
      balances: {
        from: "2026-09-01",
        to: "2026-09-16",
        opening: { USD: "0", ARS: "0", JPY: "0" },
        closing: { USD: "105", ARS: "0", JPY: "0" },
        completeCoverage: true,
      },
    };
    expect(
      (
        await app.request("/api/wallet/settings?profile=owner", {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(settings),
        })
      ).status,
    ).toBe(200);
    const report = walletReportSchema.parse(
      await (await app.request("/api/wallet?profile=owner")).json(),
    );
    expect(report.balanceReady).toBe(true);
    expect(report.native.find((row) => row.currency === "USD")).toMatchObject({
      balanceResult: "5",
      rewardsInclusive: "5",
      difference: "0",
    });
    expect(report.usd.kind).toBe("ready");
    const view = walletViewSchema.parse(
      await (await app.request("/api/wallet/view?profile=owner")).json(),
    );
    expect(view.balanceReady).toBe(true);
    expect(view.native.find((row) => row.currency === "$ USD")?.totals).toMatchObject({
      deposits: "$100.00",
      rewards: "$5.00",
      balanceResult: "$5.00",
      difference: "$0.00",
    });
    expect(view.movements.rows.map((row) => [row.type, row.amount, row.counted])).toEqual([
      ["Rakeback", "$5.00", true],
      ["Deposit", "$100.00", true],
    ]);
    expect(view.settings).toEqual(walletSettingsSchema.parse(settings));
    await app.request(
      "/api/wallet/imports",
      upload(
        "withdrawal",
        `${transferHeader}\nw1,complete,withdrawal,crypto,10,USD,0.0001,BTC,2026/09/02 12:00:00`,
      ),
    );
    const contradicted = walletReportSchema.parse(
      await (await app.request("/api/wallet?profile=owner")).json(),
    );
    expect(contradicted.balanceReady).toBe(false);
  } finally {
    database.close();
  }
});

it("the account view lists the balance window's movements, filtered and paged by the service", async () => {
  const { database, app } = setup();
  try {
    const deposits = Array.from(
      { length: 55 },
      (_, index) =>
        `d${String(index).padStart(2, "0")},complete,deposit,crypto,1,USD,0.00001,BTC,2026/09/02 12:00:${String(index).padStart(2, "0")}`,
    );
    await app.request(
      "/api/wallet/imports",
      upload(
        "deposit",
        [transferHeader, ...deposits, "old,complete,deposit,card,9,USD,,,2026/08/01 12:00:00"].join(
          "\n",
        ),
      ),
    );
    await app.request(
      "/api/wallet/imports",
      upload("reward", `${rewardHeader}\nr1,complete,weekly_bonus,2.5,ARS,2026/09/03 12:00:00`),
    );
    const view = async (query = "") =>
      walletViewSchema.parse(
        await (await app.request(`/api/wallet/view?profile=owner${query}`)).json(),
      );
    const all = await view();
    expect(all.period).toBe("All imported history");
    expect(all.movements).toMatchObject({ total: 57, inPeriod: 57, page: 1, pageSize: 50 });
    expect(all.coverage).toEqual({ withdrawals: "Not confirmed", cashRewards: false });
    expect(all.balanceCurrencies).toEqual(["USD", "ARS"]);
    expect(all.combined.kind).toBe("unavailable");
    const saved = await app.request("/api/wallet/settings?profile=owner", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        withdrawals: { kind: "none-through", date: "2026-09-30" },
        rewardsAreCash: true,
        balances: {
          from: "2026-09-01",
          to: "2026-09-30",
          opening: { JPY: "0" },
          closing: { JPY: "0" },
          completeCoverage: false,
        },
      }),
    });
    expect(saved.status).toBe(200);
    const windowed = await view("&page=2");
    expect(windowed.period).toBe("2026-09-01 – 2026-09-30");
    expect(windowed.coverage).toEqual({
      withdrawals: "None confirmed through 2026-09-30",
      cashRewards: true,
    });
    expect(windowed.balanceCurrencies).toEqual(["USD", "ARS", "JPY"]);
    expect(windowed.movements).toMatchObject({ total: 56, inPeriod: 56, page: 2 });
    // The newer reward leads page one, so page two holds the six earliest deposits.
    expect(windowed.movements.rows.map((row) => row.id)).toEqual([
      "d05",
      "d04",
      "d03",
      "d02",
      "d01",
      "d00",
    ]);
    expect(windowed.movements.rows[0]?.transfer).toEqual({
      method: "crypto",
      external: "0.00001 BTC",
    });
    const rewards = await view("&kind=reward&search=WEEKLY%20bonus&page=9");
    expect(rewards.movements).toMatchObject({ total: 1, inPeriod: 56, page: 1 });
    expect(rewards.movements.rows[0]).toMatchObject({
      id: "r1",
      type: "Weekly bonus",
      currency: "ARS",
      transfer: null,
    });
    expect((await view("&search=nothing")).movements).toMatchObject({ total: 0, rows: [] });
    for (const query of ["&kind=bets", "&page=0", "&page=x"])
      expect((await app.request(`/api/wallet/view?profile=owner${query}`)).status).toBe(400);
  } finally {
    database.close();
  }
});

it("wallet grants gate reads, imports, and account settings", async () => {
  let actor = member();
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    resolveActor: async () => LedgerResult.ok(actor),
    now: () => new Date("2026-09-16T12:00:00Z"),
    fxSource: { load: async () => LedgerResult.ok([]) },
  });
  const settings = () =>
    app.request("/api/wallet/settings", {
      method: "PUT",
      body: "{}",
      headers: { "Content-Type": "application/json" },
    });
  const reward = () =>
    app.request(
      "/api/wallet/imports",
      upload("reward", `${rewardHeader}\nr1,complete,rakeback,1,USD,2026/09/01 12:00:00`),
    );
  try {
    expect((await app.request("/api/wallet")).status).toBe(403);
    expect((await settings()).status).toBe(403);
    expect((await reward()).status).toBe(403);
    actor = member("history.read");
    expect((await app.request("/api/wallet")).status).toBe(200);
    expect((await settings()).status).toBe(403);
    expect((await reward()).status).toBe(403);
    actor = member("imports");
    expect((await reward()).status).toBe(200);
  } finally {
    database.close();
  }
});

it("wallet parser rejects invalid dates and lost precision, preserving unknown statuses for review", () => {
  expect(
    WalletLedger.parse(
      `${rewardHeader}\nr1,complete,rakeback,0.000000001,USD,2026/09/01 12:00:00`,
      "reward",
    ).ok,
  ).toBe(false);
  expect(
    WalletLedger.parse(`${rewardHeader}\nr1,complete,rakeback,1,USD,2026/02/30 12:00:00`, "reward")
      .ok,
  ).toBe(false);
  const pending = WalletLedger.parse(
    `${rewardHeader}\nr1,reversed,new_reward,1,USD,2026/09/01 12:00:00`,
    "reward",
  );
  expect(pending.ok).toBe(true);
});
