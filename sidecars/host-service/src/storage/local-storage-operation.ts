import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

export async function storageOperation<T>(
  operation: string,
  work: () => LedgerResult<T>,
): Promise<LedgerResult<T>> {
  try {
    return work();
  } catch (error) {
    console.error("ledger_storage_failure", {
      operation,
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      `Could not ${operation}. No partial write was committed. Check the local database and available disk space, then retry.`,
    );
  }
}
