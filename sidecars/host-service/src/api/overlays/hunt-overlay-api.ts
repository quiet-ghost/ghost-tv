import { Hono } from "hono";
import { bodyLimit } from "hono/body-limit";
import { compress } from "hono/compress";
import { z } from "zod";
import { LedgerProfile } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { HuntOverlay, huntOverlayStateSchema } from "@ghost-stream/domain/overlays/hunt-overlay.ts";
import { HuntOverlaySettings } from "@ghost-stream/domain/overlays/hunt-overlay-settings.ts";
import { createHuntOverlayPreview } from "@ghost-stream/domain/overlays/hunt-overlay-sample.ts";
import { HuntOverlayView } from "@ghost-stream/domain/overlays/hunt-overlay-view.ts";
import { huntOverlayExpectedSchema } from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import type {
  HuntOverlayManagement,
  HuntOverlayRecord,
  HuntOverlayStore,
} from "@ghost-stream/domain/overlays/hunt-overlay-store.ts";
import type { HuntOverlayCredentials } from "@ghost-stream/domain/overlays/hunt-overlay-credentials.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/** Hosting capabilities are injected; the request Host header never determines a source URL. */
export type HuntOverlayRuntime = {
  readonly credentials: HuntOverlayCredentials;
  readonly publicOrigin: string;
};
const changeSchema = z.strictObject({ expected: huntOverlayExpectedSchema });
const settingsRequest = changeSchema.extend({ settings: HuntOverlaySettings.schema });
const previewRequest = z.strictObject({ settings: HuntOverlaySettings.schema });
const targetRequest = changeSchema.extend({ huntId: z.uuid().nullable() });
const setupRequired = () =>
  ledgerFailureResponse({
    code: "overlay_key_unavailable",
    message:
      "Stream source hosting needs setup. Configure HUNT_OVERLAY_PUBLIC_ORIGIN and HUNT_OVERLAY_KEY, then restart the app. Appearance and hunt data are preserved.",
  });

function management(
  record: HuntOverlayRecord | null,
  runtime: HuntOverlayRuntime | null,
): HuntOverlayManagement {
  return {
    runtime: runtime ? "ready" : "setup-required",
    configuration: record
      ? {
          kind: "configured",
          revision: record.revision,
          settings: record.settings,
          link: record.link.kind,
          targetHuntId: record.targetHuntId,
        }
      : { kind: "unconfigured", settings: HuntOverlaySettings.defaults() },
  };
}

/** Owners and Ghost manage the selected profile's source; credentials remain bound to that profile. */
export function createHuntOverlayApi(store: HuntOverlayStore, runtime: HuntOverlayRuntime | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor; ownerId: string } }>();
  app.use(
    "*",
    bodyLimit({
      maxSize: 8192,
      onError: () =>
        ledgerFailureResponse({
          code: "invalid_input",
          message:
            "Overlay settings exceed 8 KiB. Reduce the request and retry; nothing was saved.",
        }),
    }),
  );
  app.use("*", async (context, next) => {
    const query = z.strictObject({ profile: z.string().optional() }).safeParse(context.req.query());
    if (!query.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Overlay management accepts only a profile selector.",
      });
    const actor = context.get("actor");
    const selected = LedgerProfile.select(actor, query.data.profile, "widgets");
    if (!selected.ok) return ledgerFailureResponse(selected.error);
    if (!LedgerProfile.widgetProfiles(actor).includes(selected.value))
      return ledgerFailureResponse({
        code: "access_denied",
        message:
          "Only the source owner or Ghost can manage this overlay. Switch to your own profile.",
      });
    context.set("ownerId", LedgerProfile.ownerId(selected.value));
    await next();
  });
  app.get("/", async (context) => {
    const result = await store.read(context.get("ownerId"));
    return result.ok
      ? context.json(management(result.value, runtime))
      : ledgerFailureResponse(result.error);
  });
  app.put("/settings", async (context) => {
    const parsed = settingsRequest.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Check the overlay colors, size, rows, and visible sections; nothing was saved.",
      });
    const result = await store.saveSettings(
      context.get("ownerId"),
      parsed.data.expected,
      parsed.data.settings,
    );
    return result.ok
      ? context.json(management(result.value, runtime))
      : ledgerFailureResponse(result.error);
  });
  app.put("/target", async (context) => {
    const parsed = targetRequest.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message:
          "Choose a saved hunt to show, or hide the current widget. Reload its status before retrying.",
      });
    const result = await store.selectHunt(
      context.get("ownerId"),
      parsed.data.expected,
      parsed.data.huntId,
    );
    return result.ok
      ? context.json(management(result.value, runtime))
      : ledgerFailureResponse(result.error);
  });
  app.use("/preview", compress());
  /**
   * The overlay ready to draw with these settings (the desktop preview): the hunt on stream, or a fictional sample
   * when nothing is shown, so appearance changes can always be judged.
   */
  app.post("/preview/view", async (context) => {
    const parsed = previewRequest.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Check the appearance settings to preview this source.",
      });
    const snapshot = await store.preview(context.get("ownerId"), parsed.data.settings);
    if (!snapshot.ok) return ledgerFailureResponse(snapshot.error);
    const state = HuntOverlay.project(snapshot.value);
    return context.json(
      state.display.kind === "empty"
        ? HuntOverlayView.build(createHuntOverlayPreview(parsed.data.settings), true)
        : HuntOverlayView.build(state, false),
    );
  });
  app.post("/preview", async (context) => {
    const parsed = previewRequest.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Check the appearance settings to preview this source.",
      });
    const snapshot = await store.preview(context.get("ownerId"), parsed.data.settings);
    return snapshot.ok
      ? context.json(huntOverlayStateSchema.parse(HuntOverlay.project(snapshot.value)))
      : ledgerFailureResponse(snapshot.error);
  });
  app.post("/link", async (context) => {
    if (!runtime) return setupRequired();
    const parsed = changeSchema.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Reload source settings before generating a link.",
      });
    const owner = context.get("ownerId");
    const issued = await runtime.credentials.issue(owner);
    if (!issued.ok) return ledgerFailureResponse(issued.error);
    const saved = await store.replaceLink(owner, parsed.data.expected, issued.value.credential);
    return saved.ok
      ? context.json({
          url: `${runtime.publicOrigin}/hunt#${issued.value.secret}`,
          management: management(saved.value, runtime),
        })
      : ledgerFailureResponse(saved.error);
  });
  app.post("/link/copy", async (context) => {
    if (!runtime) return setupRequired();
    const owner = context.get("ownerId");
    const record = await store.read(owner);
    if (!record.ok) return ledgerFailureResponse(record.error);
    if (!record.value || record.value.link.kind === "disabled")
      return ledgerFailureResponse({
        code: "not_found",
        message: "Generate your stream overlay link before copying it.",
      });
    const secret = await runtime.credentials.recover(owner, record.value.link.credential);
    return secret.ok
      ? context.json({ url: `${runtime.publicOrigin}/hunt#${secret.value}` })
      : ledgerFailureResponse(secret.error);
  });
  app.delete("/link", async (context) => {
    const parsed = changeSchema.safeParse(await context.req.json().catch(() => null));
    if (!parsed.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: "Reload source settings before disabling the link.",
      });
    const result = await store.revokeLink(context.get("ownerId"), parsed.data.expected);
    return result.ok
      ? context.json(management(result.value, runtime))
      : ledgerFailureResponse(result.error);
  });
  return app;
}
