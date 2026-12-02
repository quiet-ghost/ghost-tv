import { createBonusHuntService } from "@ghost-stream/domain/hunts/bonus-hunt-service.ts";
import { Hono } from "hono";
import { z } from "zod";
import {
  BonusHunt,
  createBonusHuntSchema,
  bonusHuntCommandSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt.ts";
import type { FxSource, FxStore } from "@ghost-stream/domain/fx/fx-report.ts";
import { rainbetSlotSlugSchema } from "@ghost-stream/domain/catalog/game-catalog.ts";
import type { GameCatalogService } from "@ghost-stream/domain/catalog/game-catalog-service.ts";
import { ReportFilter } from "@ghost-stream/domain/ledger/ledger-query.ts";
import { LedgerReport } from "@ghost-stream/domain/ledger/ledger-report.ts";
import { LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerStore } from "@ghost-stream/domain/ledger/ledger-store.ts";
import type { LedgerFailure } from "@ghost-stream/domain/ledger-result.ts";
import { BonusHuntView } from "@ghost-stream/domain/hunts/bonus-hunt-view.ts";
import { BonusHuntHistoryView } from "@ghost-stream/domain/hunts/bonus-hunt-history-view.ts";
import {
  BonusHuntPreview,
  bonusHuntPreviewInputSchema,
} from "@ghost-stream/domain/hunts/bonus-hunt-preview.ts";

const pageSchema = z.coerce.number().int().min(1).max(100_000).default(1);
const commandRequest = z.object({
  revision: z.number().int().nonnegative(),
  command: bonusHuntCommandSchema,
});
const fail = (error: LedgerFailure) =>
  Response.json(
    { error },
    {
      status:
        error.code === "access_denied"
          ? 403
          : error.code === "hunt_conflict"
            ? 409
            : error.code === "not_found"
              ? 404
              : error.code === "invalid_input"
                ? 400
                : 503,
    },
  );
/** Hunt owners and Ghost can manage live hunts; other administrators can read finished history. */
export function createBonusHuntApi(
  ledger: Pick<LedgerStore, "hunts" | "catalog" | "reportRows">,
  fx: FxStore,
  fxSource: FxSource,
  now: () => Date,
  catalog: GameCatalogService,
) {
  const commands = createBonusHuntService(ledger.hunts, ledger.catalog, fx, fxSource, now, () =>
    crypto.randomUUID(),
  );
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  app.get("/", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    const page = pageSchema.safeParse(context.req.query("page"));
    if (!page.success)
      return fail({ code: "invalid_input", message: "Choose a valid hunt-history page." });
    const canEdit = LedgerProfile.canManageHunts(actor, profile.value);
    const result = await ledger.hunts.list(
      LedgerProfile.ownerId(profile.value),
      page.data,
      !canEdit,
    );
    return result.ok ? context.json({ ...result.value, canEdit }) : fail(result.error);
  });
  app.post("/", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    if (!LedgerProfile.canManageHunts(actor, profile.value))
      return fail({
        code: "access_denied",
        message:
          "Only the profile owner or Ghost can create and edit this person's hunts. Choose your own profile.",
      });
    const parsed = createBonusHuntSchema.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return fail({
        code: "invalid_input",
        message:
          parsed.error.issues[0]?.message ?? "Check the hunt title, currency, target, and date.",
      });
    const hunt = BonusHunt.create(
      parsed.data,
      profile.value,
      crypto.randomUUID(),
      now().toISOString(),
    );
    const saved = await ledger.hunts.create(LedgerProfile.ownerId(profile.value), hunt);
    return saved.ok ? context.json(saved.value, 201) : fail(saved.error);
  });
  app.post("/:id/commands", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    if (!LedgerProfile.canManageHunts(actor, profile.value))
      return fail({
        code: "access_denied",
        message: "Only the hunt owner or Ghost can change this hunt.",
      });
    const parsed = commandRequest.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return fail({
        code: "invalid_input",
        message: parsed.error.issues[0]?.message ?? "Check the bonus details; nothing saved.",
      });
    const owner = LedgerProfile.ownerId(profile.value);
    const saved = await commands.command(
      owner,
      context.req.param("id"),
      parsed.data.revision,
      parsed.data.command,
      context.req.raw.signal,
    );
    return saved.ok ? context.json(saved.value) : fail(saved.error);
  });
  app.delete("/:id", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    if (!LedgerProfile.canManageHunts(actor, profile.value))
      return fail({
        code: "access_denied",
        message: "Only the hunt owner or Ghost can permanently delete this hunt.",
      });
    const input = z
      .object({ revision: z.number().int().nonnegative() })
      .safeParse(await context.req.json().catch(() => null));
    const id = z.uuid().safeParse(context.req.param("id"));
    if (!input.success || !id.success)
      return fail({
        code: "invalid_input",
        message: "Reload the hunt and confirm its deletion. No data was deleted.",
      });
    const result = await ledger.hunts.remove(
      LedgerProfile.ownerId(profile.value),
      id.data,
      input.data.revision,
    );
    return result.ok ? context.json({ deletedId: result.value }) : fail(result.error);
  });
  app.get("/catalog", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "hunts",
    );
    if (!profile.ok) return fail(profile.error);
    const query = z
      .string()
      .trim()
      .max(100)
      .safeParse(context.req.query("query") ?? "");
    if (!query.success)
      return fail({ code: "invalid_input", message: "Game search is limited to 100 characters." });
    const page = pageSchema.safeParse(context.req.query("page"));
    if (!page.success)
      return fail({ code: "invalid_input", message: "Choose a valid catalog page." });
    const result = await catalog.page(query.data, page.data);
    return result.ok ? context.json(result.value) : fail(result.error);
  });
  app.get("/played-games", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "hunts",
    );
    if (!profile.ok) return fail(profile.error);
    const query = z
      .string()
      .trim()
      .max(100)
      .safeParse(context.req.query("query") ?? "");
    if (!query.success)
      return fail({ code: "invalid_input", message: "Game search is limited to 100 characters." });
    const played = await ledger.hunts.playedGames(LedgerProfile.ownerId(profile.value), query.data);
    return played.ok ? context.json({ games: played.value }) : fail(played.error);
  });
  app.post("/catalog/refresh", async (context) => {
    const saved = await catalog.refresh();
    return saved.ok ? context.json({ count: saved.value }) : fail(saved.error);
  });
  app.post("/catalog/resolve", async (context) => {
    const input = z
      .object({ slug: rainbetSlotSlugSchema })
      .safeParse(await context.req.json().catch(() => null));
    if (!input.success)
      return fail({ code: "invalid_input", message: "Select a Rainbet slot from the catalog." });
    const saved = await catalog.resolve(input.data.slug, context.req.raw.signal);
    return saved.ok ? context.json(saved.value) : fail(saved.error);
  });
  app.get("/catalog/game", async (context) => {
    const slug = rainbetSlotSlugSchema.safeParse(context.req.query("slug"));
    if (!slug.success)
      return fail({ code: "invalid_input", message: "Select a Rainbet slot from the catalog." });
    const game = await catalog.resolve(
      slug.data,
      AbortSignal.any([context.req.raw.signal, AbortSignal.timeout(20_000)]),
    );
    return game.ok ? context.json(game.value) : fail(game.error);
  });
  app.get("/game-context", async (context) => {
    const profile = LedgerProfile.select(
      context.get("actor"),
      context.req.query("profile"),
      "hunts",
    );
    if (!profile.ok) return fail(profile.error);
    const input = z
      .object({ game: z.string().min(1).max(250), provider: z.string().min(1).max(150) })
      .safeParse(context.req.query());
    if (!input.success)
      return fail({
        code: "invalid_input",
        message: "Select a game and provider to view imported history.",
      });
    const rows = await ledger.reportRows(
      LedgerProfile.ownerId(profile.value),
      ReportFilter.schema.parse(input.data),
    );
    if (!rows.ok) return fail(rows.error);
    const currencies = [...new Set(rows.value.map((row) => row.currency))];
    return context.json({
      reports: currencies.map((currency) =>
        LedgerReport.native(
          rows.value.filter((row) => row.currency === currency),
          currency,
        ),
      ),
    });
  });
  /** Saved hunts as history rows, amounts formatted by the service (the desktop client renders them as is). */
  app.get("/history", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    const page = pageSchema.safeParse(context.req.query("page"));
    if (!page.success)
      return fail({ code: "invalid_input", message: "Choose a valid hunt-history page." });
    const canEdit = LedgerProfile.canManageHunts(actor, profile.value);
    const result = await ledger.hunts.list(
      LedgerProfile.ownerId(profile.value),
      page.data,
      !canEdit,
    );
    return result.ok
      ? context.json(BonusHuntHistoryView.build(result.value, canEdit))
      : fail(result.error);
  });
  /** A typed stake or payout valued with the hunt's saved rates; a read, so nothing is saved. */
  app.get("/:id/preview", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    const input = bonusHuntPreviewInputSchema.safeParse(context.req.query());
    if (!input.success)
      return fail({
        code: "invalid_input",
        message: "Name a stake and its currency, or a bonus and its payout, to preview.",
      });
    const hunt = await ledger.hunts.read(
      LedgerProfile.ownerId(profile.value),
      context.req.param("id"),
    );
    if (!hunt.ok) return fail(hunt.error);
    const preview = BonusHuntPreview.build(hunt.value, input.data);
    return preview.ok ? context.json(preview.value) : fail(preview.error);
  });
  /** A hunt ready to show, amounts formatted by the service (the desktop client renders it as is). */
  app.get("/:id/view", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    const result = await ledger.hunts.read(
      LedgerProfile.ownerId(profile.value),
      context.req.param("id"),
    );
    return result.ok ? context.json(BonusHuntView.build(result.value)) : fail(result.error);
  });
  app.get("/:id", async (context) => {
    const actor = context.get("actor");
    const profile = LedgerProfile.select(actor, context.req.query("profile"), "hunts");
    if (!profile.ok) return fail(profile.error);
    const result = await ledger.hunts.read(
      LedgerProfile.ownerId(profile.value),
      context.req.param("id"),
    );
    if (!result.ok) return fail(result.error);
    if (!LedgerProfile.canManageHunts(actor, profile.value) && BonusHunt.active(result.value))
      return fail({
        code: "access_denied",
        message:
          "Only the hunt owner or Ghost can view this active hunt. View finished history instead.",
      });
    return context.json(result.value);
  });
  return app;
}
