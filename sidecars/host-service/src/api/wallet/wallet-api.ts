import { Hono } from "hono";
import { LedgerProfile, ledgerProfileIdSchema } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerStore } from "@ghost-stream/domain/ledger/ledger-store.ts";
import type { FxStore } from "@ghost-stream/domain/fx/fx-report.ts";
import {
  walletKindSchema,
  WalletLedger,
  walletSettingsSchema,
} from "@ghost-stream/domain/wallet/wallet-ledger.ts";
import { WalletReport } from "@ghost-stream/domain/wallet/wallet-report.ts";
import { ReportFilter } from "@ghost-stream/domain/ledger/ledger-query.ts";
import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";
import { WalletView, walletMovementQuerySchema } from "@ghost-stream/domain/wallet/wallet-view.ts";

const fail = (error: LedgerFailure) =>
  Response.json(
    { error },
    {
      status:
        error.code === "access_denied"
          ? 403
          : error.code === "import_conflict"
            ? 409
            : error.code === "invalid_input"
              ? 400
              : 503,
    },
  );
const invalid = (message: string) => fail({ code: "invalid_input", message });
/** Parent middleware resolves actor and limits upload bytes before wallet routes run. */
export function createWalletApi(ledger: LedgerStore, fx: FxStore, now: () => Date) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.get("/imports", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return fail(profile.error);
    const result = await ledger.wallet.imports(LedgerProfile.ownerId(profile.value));
    return result.ok ? context.json(result.value) : fail(result.error);
  });
  app.get("/", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return fail(profile.error);
    const owner = LedgerProfile.ownerId(profile.value);
    const workspace = await ledger.wallet.workspace(owner);
    if (!workspace.ok) return fail(workspace.error);
    const balances = workspace.value.settings.balances;
    const rows = await ledger.reportRows(
      owner,
      ReportFilter.schema.parse({ from: balances?.from ?? "", to: balances?.to ?? "" }),
    );
    if (!rows.ok) return fail(rows.error);
    const quotes = await fx.readQuotes();
    if (!quotes.ok) return fail(quotes.error);
    return context.json(WalletReport.build(workspace.value, rows.value, quotes.value));
  });
  /**
   * The account ready to show, amounts formatted by the service (the desktop client renders it as is). `kind`,
   * `search` and the 1-based `page` pick which of the period's movements are listed.
   */
  app.get("/view", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "history.read",
    );
    if (!profile.ok) return fail(profile.error);
    const query = walletMovementQuerySchema.safeParse({
      kind: context.req.query("kind"),
      search: context.req.query("search"),
      page: context.req.query("page"),
    });
    if (!query.success)
      return invalid(
        "Invalid movement filter: use kind all, deposit, withdrawal or reward, a search up to 200 characters, and a positive page.",
      );
    const owner = LedgerProfile.ownerId(profile.value);
    const workspace = await ledger.wallet.workspace(owner);
    if (!workspace.ok) return fail(workspace.error);
    const balances = workspace.value.settings.balances;
    const rows = await ledger.reportRows(
      owner,
      ReportFilter.schema.parse({ from: balances?.from ?? "", to: balances?.to ?? "" }),
    );
    if (!rows.ok) return fail(rows.error);
    const quotes = await fx.readQuotes();
    if (!quotes.ok) return fail(quotes.error);
    return context.json(
      WalletView.build(WalletReport.build(workspace.value, rows.value, quotes.value), query.data),
    );
  });
  app.put("/settings", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "imports",
    );
    if (!profile.ok) return fail(profile.error);
    const parsed = walletSettingsSchema.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return invalid(
        `Invalid account settings: ${parsed.error.issues[0]?.message ?? "Check balances and dates"}. Nothing saved.`,
      );
    const saved = await ledger.wallet.settings(LedgerProfile.ownerId(profile.value), parsed.data);
    return saved.ok ? context.json(saved.value) : fail(saved.error);
  });
  for (const path of ["/preview", "/imports"])
    app.post(path, async (context) => {
      const body = await context.req.formData().catch(() => null);
      if (!body) return invalid("Choose a wallet CSV file and profile.");
      const selected = ledgerProfileIdSchema.safeParse(body.get("profile"));
      if (!selected.success) return invalid("Select whose wallet history is being imported.");
      const profile = LedgerProfile.select(context.get("actor"), selected.data, "imports");
      if (!profile.ok) return fail(profile.error);
      const kind = walletKindSchema.safeParse(body.get("kind"));
      const file = body.get("file");
      if (
        !kind.success ||
        !(file instanceof File) ||
        !file.name ||
        file.name.length > 255 ||
        file.size > 20 * 1024 * 1024
      )
        return invalid(
          "Choose a deposit, reward, or withdrawal export up to 20 MiB and its import type.",
        );
      const bytes = await file.arrayBuffer();
      let text: string;
      try {
        text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
      } catch {
        return invalid("Wallet CSV is not valid UTF-8. Choose the original export.");
      }
      const records = WalletLedger.parse(text, kind.data);
      if (!records.ok) return fail(records.error);
      const hash = Array.from(
        new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
        (value) => value.toString(16).padStart(2, "0"),
      ).join("");
      const result = await ledger.wallet.merge(
        LedgerProfile.ownerId(profile.value),
        records.value,
        path === "/preview" ? null : { hash, filename: file.name, importedAt: now().toISOString() },
      );
      return result.ok
        ? context.json({ profileId: profile.value, kind: kind.data, summary: result.value })
        : fail(result.error);
    });
  return app;
}
