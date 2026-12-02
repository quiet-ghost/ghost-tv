import { readFileSync } from "node:fs";
import { parseEnv } from "node:util";
import { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { serverSettingsSchema } from "./server-settings.ts";

const savedOverlaySchema = z.strictObject({
  HUNT_OVERLAY_PUBLIC_ORIGIN: z.string().optional(),
  HUNT_OVERLAY_PORT: z.string().optional(),
  HUNT_OVERLAY_KEY: z.string().optional(),
});
type SavedOverlay = z.infer<typeof savedOverlaySchema>;
/** Validated listener, access, database and overlay settings for one service process. */
export type ServerSettings = z.infer<typeof serverSettingsSchema>;

/** Saved overlay defaults augment normal environment loading; explicit environment values win without mutating either source. */
export function loadServerSettings(
  environment: Readonly<NodeJS.ProcessEnv>,
  filename: string,
): LedgerResult<ServerSettings> {
  let saved: SavedOverlay | null = null;
  try {
    const parsed = savedOverlaySchema.safeParse(parseEnv(readFileSync(filename, "utf8")));
    if (!parsed.success)
      return LedgerResult.error(
        "invalid_input",
        `Saved overlay settings must contain only HUNT_OVERLAY_PUBLIC_ORIGIN, HUNT_OVERLAY_PORT, and HUNT_OVERLAY_KEY. Check ${filename}; no settings were changed.`,
      );
    saved = parsed.data;
  } catch (error) {
    if (!(error instanceof Error && "code" in error && error.code === "ENOENT"))
      return LedgerResult.error(
        "storage_unavailable",
        `Could not load ${filename}. Check the file's permissions and dotenv syntax, then restart. Existing settings were preserved.`,
      );
  }
  const settings = serverSettingsSchema.safeParse({
    ...environment,
    // Setup escapes dollars for Bun's optional --env-file path; parseEnv deliberately does not expand variables.
    HUNT_OVERLAY_PUBLIC_ORIGIN:
      environment["HUNT_OVERLAY_PUBLIC_ORIGIN"] ??
      saved?.HUNT_OVERLAY_PUBLIC_ORIGIN?.replaceAll("\\$", "$"),
    HUNT_OVERLAY_PORT: environment["HUNT_OVERLAY_PORT"] ?? saved?.HUNT_OVERLAY_PORT,
    HUNT_OVERLAY_KEY: environment["HUNT_OVERLAY_KEY"] ?? saved?.HUNT_OVERLAY_KEY,
  });
  if (!settings.success)
    return LedgerResult.error(
      "invalid_input",
      `Invalid startup settings: ${settings.error.issues.map((issue) => `${issue.path.join(".") || "settings"}: ${issue.message}`).join("; ")}`,
    );
  if (saved !== null && settings.data.overlay.kind === "disabled")
    return LedgerResult.error(
      "invalid_input",
      "data/hunt-overlay.env contains no overlay settings. Complete its HUNT_OVERLAY_PUBLIC_ORIGIN and HUNT_OVERLAY_KEY before restarting; the existing file was preserved.",
    );
  return LedgerResult.ok(settings.data);
}
