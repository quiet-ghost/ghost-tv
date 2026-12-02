import { z } from "zod";
import { huntOverlayHostingSchema } from "./hunt-overlay-settings.ts";

const localSettingsSchema = z.object({
  PORT: z.coerce.number().int().min(1024).max(65535).default(3000),
  VITE_PORT: z.coerce.number().int().min(1024).max(65535).default(5173),
  DB_PATH: z.string().min(1).default("data/ledger.sqlite"),
  TAILNET_ACCESS: z.enum(["true", "false"]).default("false"),
});

/** Settings of the removed Cloudflare Access mode; any of them present is rejected rather than ignored. */
const removedAccessSettings = [
  "ACCESS_MODE",
  "CF_PUBLIC_ORIGIN",
  "CF_ACCESS_ISSUER",
  "CF_ACCESS_AUD",
  "GHOST_EMAIL",
] as const;

/** Listener, database and overlay settings; access is always loopback (or this machine's tailnet in checkout runs). */
export const serverSettingsSchema = localSettingsSchema
  .extend({
    ACCESS_MODE: z.string().optional(),
    CF_PUBLIC_ORIGIN: z.string().optional(),
    CF_ACCESS_ISSUER: z.string().optional(),
    CF_ACCESS_AUD: z.string().optional(),
    GHOST_EMAIL: z.string().optional(),
    HUNT_OVERLAY_PUBLIC_ORIGIN: z.string().optional(),
    HUNT_OVERLAY_PORT: z.string().optional(),
    HUNT_OVERLAY_KEY: z.string().optional(),
  })
  .transform((input, context) => {
    const local = localSettingsSchema.parse(input);
    if (local.PORT === local.VITE_PORT) {
      context.addIssue({
        code: "custom",
        path: ["VITE_PORT"],
        message: "Use different PORT and VITE_PORT values so API and dashboard can run together.",
      });
      return z.NEVER;
    }
    const overlay = huntOverlayHostingSchema.safeParse(input);
    if (!overlay.success) {
      for (const issue of overlay.error.issues)
        context.addIssue({ code: "custom", path: issue.path, message: issue.message });
      return z.NEVER;
    }
    if (
      overlay.data.kind === "enabled" &&
      (overlay.data.port === local.PORT || overlay.data.port === local.VITE_PORT)
    ) {
      context.addIssue({
        code: "custom",
        path: ["HUNT_OVERLAY_PORT"],
        message:
          "Use a distinct overlay origin and a loopback port different from PORT and VITE_PORT.",
      });
      return z.NEVER;
    }
    const removed = removedAccessSettings.filter((key) => input[key] !== undefined);
    if (removed.length > 0) {
      context.addIssue({
        code: "custom",
        message: `Cloudflare Access mode was removed (specs/standalone-host.md). Remove ${removed.join(", ")} and restart.`,
      });
      return z.NEVER;
    }
    return { ...local, overlay: overlay.data };
  });
