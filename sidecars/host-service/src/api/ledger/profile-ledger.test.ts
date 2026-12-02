import { expect, it } from "bun:test";
import { createLocalLedger } from "../../storage/local-ledger";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor, profileListSchema } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerProfileId } from "@ghost-stream/domain/ledger-profile.ts";
import {
  assignedImportSchema,
  profileComparisonSchema,
} from "@ghost-stream/domain/ledger/profile-report.ts";
import { historyPageSchema, workspaceSchema } from "@ghost-stream/domain/ledger/ledger-store.ts";
import { ledgerReportSchema } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { createLedgerApi } from "../ledger-api";
import { RainbetCsv } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import { currencyBreakdownSchema } from "@ghost-stream/domain/ledger/profile-report.ts";
import { ToolGrants } from "@ghost-stream/domain/host/tool-grants.ts";
import type { ToolGrant } from "@ghost-stream/domain/host/tool-grants.ts";
import { twitchUserIdSchema } from "@ghost-stream/domain/twitch/auth/twitch-identity.ts";

const member = (...grants: ToolGrant[]) =>
  LedgerActor.member(twitchUserIdSchema.parse("2002"), ToolGrants.normalize(grants));

const header = "ID,Game,Provider,Amount,Multiplier,Payout,Currency,Status,Created At,Updated At";
const ghostRows = [
  "shared,Slot A,Hacksaw,1,2,2,USD,complete,2026/09/03 08:00:00,2026/09/03 08:00:01",
  "loss,Slot B,Hacksaw,99,0,0,USD,complete,2026/09/03 08:01:00,2026/09/03 08:01:01",
];
const laterRow =
  "newer,Slot A,Hacksaw,1000,0.5,500,ARS,complete,2026/09/16 08:46:39,2026/09/16 08:46:41";

it("rejects profile metadata whose import destinations are not visible", () => {
  const access = {
    role: "member",
    signedInProfileId: "owner",
    profileIds: ["owner"],
    importProfileIds: ["owner"],
    widgetProfileIds: [],
    grants: ["imports"],
  };
  expect(profileListSchema.safeParse(access).success).toBe(true);
  expect(profileListSchema.safeParse({ ...access, profileIds: [] }).success).toBe(false);
  expect(profileListSchema.safeParse({ ...access, profileIds: ["membera"] }).success).toBe(false);
  expect(profileListSchema.safeParse({ ...access, grants: ["moderation"] }).success).toBe(false);
});

function profileUpload(profile: LedgerProfileId, rows: readonly string[]) {
  const body = new FormData();
  body.set("profile", profile);
  body.set("file", new File([[header, ...rows].join("\n")], "bets.csv"));
  return { method: "POST", body };
}

it("merges overlapping exports and defaults history to all source currencies", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    now: () => new Date("2026-09-16T12:00:00.000Z"),
  });
  try {
    expect((await app.request("/api/imports", profileUpload("owner", ghostRows))).status).toBe(200);
    const overlap = assignedImportSchema.parse(
      await (
        await app.request("/api/imports", profileUpload("owner", [...ghostRows, laterRow]))
      ).json(),
    );
    expect(overlap.profileId).toBe("owner");
    expect(overlap.summary).toMatchObject({ inserted: 1, unchanged: 2, updated: 0 });
    const repeat = assignedImportSchema.parse(
      await (
        await app.request("/api/imports", profileUpload("owner", [...ghostRows, laterRow]))
      ).json(),
    );
    expect(repeat.summary).toMatchObject({ inserted: 0, unchanged: 3, updated: 0 });
    const olderSubset = assignedImportSchema.parse(
      await (await app.request("/api/imports", profileUpload("owner", ghostRows))).json(),
    );
    expect(olderSubset.summary).toMatchObject({ inserted: 0, unchanged: 2, updated: 0 });
    const history = historyPageSchema.parse(
      await (await app.request("/api/history?profile=owner&currency=USD")).json(),
    );
    expect(history.total).toBe(3);
    expect(history.rows[0]).toMatchObject({ currency: "ARS", createdAt: "2026-09-16 08:46:39" });
    const usdHistory = historyPageSchema.parse(
      await (
        await app.request("/api/history?profile=owner&currency=ARS&sourceCurrency=USD")
      ).json(),
    );
    expect(usdHistory.total).toBe(2);
    expect(usdHistory.rows[0]?.createdAt).toBe("2026-09-03 08:01:00");
    const native = ledgerReportSchema.parse(
      await (await app.request("/api/report?profile=owner&currency=USD&sourceCurrency=USD")).json(),
    );
    expect(native.summary).toMatchObject({
      wagered: "100.0000",
      returned: "2.0000",
      pnl: "-98.0000",
      rtp: 2,
    });
    expect(native.coverage).toMatchObject({ records: 2, to: "2026-09-03 08:01:00" });
    const currencies = currencyBreakdownSchema.parse(
      await (await app.request("/api/currencies?profile=owner")).json(),
    );
    expect(
      currencies.currencies.find((entry) => entry.valuation.currency === "ARS")?.summary,
    ).toMatchObject({ wagered: "1000.0000", returned: "500.0000", pnl: "-500.0000", rtp: 50 });

    const workspace = workspaceSchema.parse(
      await (await app.request("/api/workspace?profile=owner")).json(),
    );
    expect(workspace.rows).toBe(3);
    const comparison = profileComparisonSchema.parse(
      await (await app.request("/api/comparison?currency=USD&sourceCurrency=USD")).json(),
    );
    expect(comparison.profiles.map((entry) => [entry.profileId, entry.importedRecords])).toEqual([
      ["owner", 3],
    ]);
  } finally {
    database.close();
  }
});

it("stores the owner's history under the single owner storage key", async () => {
  const database = createLocalLedger(":memory:");
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
    now: () => new Date("2026-09-16T12:00:00.000Z"),
  });
  try {
    const parsed = RainbetCsv.parse([header, ...ghostRows].join("\n"));
    if (!parsed.ok) throw new Error(parsed.error.message);
    await database.ledger.importBets("owner", parsed.value, {
      filename: "existing.csv",
      hash: "fixture",
      importedAt: "2026-09-16T12:00:00.000Z",
    });
    const workspace = workspaceSchema.parse(await (await app.request("/api/workspace")).json());
    expect(workspace.rows).toBe(2);
    expect((await app.request("/api/workspace?profile=membera")).status).toBe(400);
  } finally {
    database.close();
  }
});

it("requires an import profile and limits members to their grants", async () => {
  const database = createLocalLedger(":memory:");
  let actor = member();
  const common = {
    ledger: database.ledger,
    fx: database.fx,
    fxSource: { load: async () => LedgerResult.error("fx_unavailable", "Offline test source") },
    now: () => new Date("2026-09-16T12:00:00.000Z"),
  };
  const owner = createLedgerApi({
    ...common,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
  });
  const delegated = createLedgerApi({
    ...common,
    resolveActor: async () => LedgerResult.ok(actor),
  });
  try {
    const body = new FormData();
    body.set("file", new File([[header, ...ghostRows].join("\n")], "bets.csv"));
    expect((await owner.request("/api/imports", { method: "POST", body })).status).toBe(400);
    expect((await owner.request("/api/imports", profileUpload("owner", ghostRows))).status).toBe(
      200,
    );

    expect((await delegated.request("/api/report")).status).toBe(403);
    expect(
      profileListSchema.parse(await (await delegated.request("/api/profiles")).json()),
    ).toMatchObject({
      role: "member",
      profileIds: [],
      importProfileIds: [],
      grants: [],
    });

    actor = member("history.read");
    expect((await delegated.request("/api/report")).status).toBe(200);
    expect(
      (await delegated.request("/api/imports", profileUpload("owner", ghostRows))).status,
    ).toBe(403);

    actor = member("imports");
    expect(
      (await delegated.request("/api/imports", profileUpload("owner", ghostRows))).status,
    ).toBe(200);
    const own = workspaceSchema.parse(await (await delegated.request("/api/workspace")).json());
    expect(own.rows).toBe(2);

    actor = member(...ToolGrants.normalize(["history.read", "imports", "hunts", "widgets"]));
    expect((await delegated.request("/api/comparison")).status).toBe(403);
  } finally {
    database.close();
  }
});
