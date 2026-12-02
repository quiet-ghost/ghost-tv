import { chmod, mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

import { serviceRegistrationSchema } from "@ghost-stream/domain/host/service-registration.ts";
import type { ServiceRegistration } from "@ghost-stream/domain/host/service-registration.ts";

/** Atomic and owner-only: written to a temporary file with mode 0600, then renamed into place. */
export async function writeServiceRegistration(
  file: string,
  registration: ServiceRegistration,
): Promise<LedgerResult<void>> {
  const temporary = `${file}.${registration.pid}.tmp`;
  try {
    await mkdir(dirname(file), { recursive: true, mode: 0o700 });
    await writeFile(temporary, JSON.stringify(serviceRegistrationSchema.parse(registration)), {
      mode: 0o600,
    });
    await chmod(temporary, 0o600);
    await rename(temporary, file);
    return LedgerResult.ok(undefined);
  } catch {
    await rm(temporary, { force: true });
    return LedgerResult.error(
      "storage_unavailable",
      `Could not write ${file}. Check that the data folder is writable; the service did not start accepting owner requests.`,
    );
  }
}

export async function readServiceRegistration(
  file: string,
): Promise<LedgerResult<ServiceRegistration>> {
  let text: string;
  try {
    text = await readFile(file, "utf8");
  } catch {
    return LedgerResult.error(
      "not_found",
      "No ghost-stream service is registered. Start the service, then retry.",
    );
  }
  try {
    const parsed = serviceRegistrationSchema.safeParse(JSON.parse(text));
    if (parsed.success) return LedgerResult.ok(parsed.data);
  } catch {
    // Reported below.
  }
  return LedgerResult.error(
    "invalid_input",
    `${file} is not a valid service registration. Restart the service to rewrite it.`,
  );
}

/** Removes the registration only if it still belongs to `pid`, so a newer instance's file survives. */
export async function removeServiceRegistration(file: string, pid: number): Promise<void> {
  const current = await readServiceRegistration(file);
  if (current.ok && current.value.pid === pid) await rm(file, { force: true });
}
