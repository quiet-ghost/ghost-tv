import { mkdir, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
import type { z } from "zod";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { huntOverlayHostingSchema } from "./hunt-overlay-settings";

type OverlayEnvironment = z.input<typeof huntOverlayHostingSchema>;
type OverlaySetup = {
  readonly filename: string;
  readonly publicOrigin: string;
  readonly port: number;
};

/** Writes a private, exclusive environment file; existing settings/keys are never overwritten or returned. */
export async function writeHuntOverlayEnvironment(
  filename: string,
  input: OverlayEnvironment,
): Promise<LedgerResult<OverlaySetup>> {
  const parsed = huntOverlayHostingSchema.safeParse(input);
  if (!parsed.success || parsed.data.kind !== "enabled")
    return LedgerResult.error(
      "invalid_input",
      "Provide a valid HTTPS source origin, port, and 64-character hexadecimal key. No configuration file was written.",
    );
  const settings = parsed.data;
  // Bun expands dollar references in dotenv values, including an otherwise-valid URL hostname.
  const publicOrigin = settings.publicOrigin.replaceAll("$", "\\$");
  const content = `HUNT_OVERLAY_PUBLIC_ORIGIN=${publicOrigin}\nHUNT_OVERLAY_PORT=${settings.port}\nHUNT_OVERLAY_KEY=${settings.key}\n`;
  try {
    await mkdir(dirname(filename), { recursive: true, mode: 0o700 });
  } catch {
    return LedgerResult.error(
      "storage_unavailable",
      "Could not prepare the overlay settings directory. Check its path and permissions; no configuration file was written.",
    );
  }
  try {
    await writeFile(filename, content, { flag: "wx", mode: 0o600 });
    return LedgerResult.ok({ filename, publicOrigin: settings.publicOrigin, port: settings.port });
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "EEXIST")
      return LedgerResult.error(
        "overlay_conflict",
        "Overlay settings already exist and were preserved. Run bun run dev to load them automatically, or edit the saved hostname/port while retaining the existing key.",
      );
    return LedgerResult.error(
      "storage_unavailable",
      "Could not write the overlay environment file. Check directory permissions and free space; inspect any incomplete new file before retrying. No existing file was replaced.",
    );
  }
}
