import type { Database } from "bun:sqlite";
import { z } from "zod";
import {
  hostWorkspaceSchema,
  sealedSecretSchema,
} from "@ghost-stream/domain/host/host-workspaces.ts";
import type {
  HostWorkspaceRecord,
  HostWorkspaceStore,
} from "@ghost-stream/domain/host/host-workspaces.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";

const storedWorkspace = z.object({ payload: z.string() });
const recordSchema = hostWorkspaceSchema.extend({ sealed: sealedSecretSchema });

function workspaceStorage<T>(work: () => LedgerResult<T>): LedgerResult<T> {
  try {
    return work();
  } catch (error) {
    console.error("host_workspaces_storage_failure", {
      cause: error instanceof Error ? error.name : "unknown",
    });
    return LedgerResult.error(
      "storage_unavailable",
      "Could not access saved workspaces. Check the database and retry; no workspace was changed.",
    );
  }
}

const decode = (row: z.infer<typeof storedWorkspace>): HostWorkspaceRecord =>
  recordSchema.parse(JSON.parse(row.payload));

/** Workspaces joined from invites, one per host origin. */
export function createLocalHostWorkspaces(sqlite: Database): HostWorkspaceStore {
  return {
    list: () =>
      workspaceStorage(() =>
        LedgerResult.ok(
          sqlite
            .query("SELECT payload FROM host_workspaces ORDER BY origin")
            .all()
            .map((row) => {
              const { sealed: _sealed, ...workspace } = decode(storedWorkspace.parse(row));
              return workspace;
            }),
        ),
      ),
    read: (id) =>
      workspaceStorage(() => {
        const row = sqlite.query("SELECT payload FROM host_workspaces WHERE id = ?").get(id);
        return LedgerResult.ok(row === null ? null : decode(storedWorkspace.parse(row)));
      }),
    save: (record) =>
      workspaceStorage(() => {
        const parsed = recordSchema.parse(record);
        sqlite.transaction(() => {
          sqlite.query("DELETE FROM host_workspaces WHERE origin = ?").run(parsed.origin);
          sqlite
            .query("INSERT INTO host_workspaces (id, origin, payload) VALUES (?, ?, ?)")
            .run(parsed.id, parsed.origin, JSON.stringify(parsed));
        })();
        return LedgerResult.ok(undefined);
      }),
    remove: (id) =>
      workspaceStorage(() => {
        sqlite.query("DELETE FROM host_workspaces WHERE id = ?").run(id);
        return LedgerResult.ok(undefined);
      }),
  };
}
