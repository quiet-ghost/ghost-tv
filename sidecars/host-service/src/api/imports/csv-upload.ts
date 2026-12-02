import { z } from "zod";
import { RainbetCsv } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import type { ParsedImport } from "@ghost-stream/domain/ledger/rainbet-csv.ts";
import type { ImportMetadata } from "@ghost-stream/domain/ledger/bet-import.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerProfile, ledgerProfileIdSchema } from "@ghost-stream/domain/ledger-profile.ts";
import type { LedgerActor, LedgerProfileId } from "@ghost-stream/domain/ledger-profile.ts";

type CsvUpload = {
  readonly profileId: LedgerProfileId;
  readonly input: ParsedImport;
  readonly metadata: ImportMetadata;
};

/** File parsing and hashing use Web APIs, so the import boundary is portable to Workers. */
export async function readCsvUpload(
  request: Request,
  now: () => Date,
  actor: LedgerActor,
): Promise<LedgerResult<CsvUpload>> {
  try {
    const body = await request.formData();
    const profile = ledgerProfileIdSchema.safeParse(body.get("profile"));
    if (!profile.success)
      return LedgerResult.error(
        "invalid_input",
        "The upload names no workspace profile (send profile=owner). No records were changed.",
      );
    const selection = LedgerProfile.select(actor, profile.data, "imports");
    if (!selection.ok) return selection;
    const file = body.get("file");
    if (!(file instanceof File) || !z.string().min(1).max(255).safeParse(file.name).success) {
      return LedgerResult.error(
        "invalid_input",
        "Choose a Rainbet CSV or .txt export in the file field. Existing history is preserved.",
      );
    }
    if (file.size > RainbetCsv.maxBytes) {
      return LedgerResult.error(
        "invalid_input",
        "The export exceeds 20 MiB. Export a smaller date range; existing history is preserved.",
      );
    }
    const bytes = await file.arrayBuffer();
    const parsed = RainbetCsv.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
    if (!parsed.ok) return parsed;
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    const hash = Array.from(new Uint8Array(digest), (byte) =>
      byte.toString(16).padStart(2, "0"),
    ).join("");
    return LedgerResult.ok({
      profileId: selection.value,
      input: parsed.value,
      metadata: { filename: file.name, hash, importedAt: now().toISOString() },
    });
  } catch {
    return LedgerResult.error(
      "invalid_input",
      "Could not read the upload as UTF-8 CSV. Choose the original Rainbet export and retry; existing history is preserved.",
    );
  }
}
