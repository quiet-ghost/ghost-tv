import { createServer } from "node:net";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

/** Startup checks name only the loopback ports this development stack needs. */
export type DevelopmentPort = { readonly name: string; readonly port: number };

function probeDevelopmentPort(listener: DevelopmentPort): Promise<string | null> {
  return new Promise((resolve) => {
    const server = createServer((socket) => socket.destroy());
    server.once("error", (error: NodeJS.ErrnoException) =>
      resolve(
        error.code === "EADDRINUSE"
          ? `${listener.name} (${listener.port}) is already in use`
          : `${listener.name} (${listener.port}) could not be checked; check local bind permissions`,
      ),
    );
    server.listen(listener.port, "127.0.0.1", () =>
      server.close((error) =>
        resolve(
          error ? `${listener.name} (${listener.port}) could not finish its startup check` : null,
        ),
      ),
    );
  });
}

/** Checks before building or opening the database; a duplicate launch leaves the existing app and assets intact. */
export async function checkDevelopmentPorts(
  listeners: readonly DevelopmentPort[],
): Promise<LedgerResult<void>> {
  const results = await Promise.all(listeners.map(probeDevelopmentPort));
  const failures = results.filter((message) => message !== null);
  return failures.length
    ? LedgerResult.error(
        "request_failed",
        `Cannot start Rainbet dev: ${failures.join("; ")}. Stop the existing bun run dev process (Ctrl+C in its terminal), or free these ports, then run bun run dev again. Existing services and build assets were preserved.`,
      )
    : LedgerResult.ok(undefined);
}
