import { Database } from "bun:sqlite";
import { expect, it } from "bun:test";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLocalLedger } from "./local-ledger";

it("refuses a database migrated before the ghost-stream baseline and leaves it untouched", async () => {
  const directory = await mkdtemp(join(tmpdir(), "ghost-stream-baseline-"));
  const filename = join(directory, "ledger.sqlite");
  try {
    const legacy = new Database(filename, { create: true });
    legacy.exec(
      "CREATE TABLE __drizzle_migrations (id INTEGER PRIMARY KEY, hash TEXT NOT NULL, created_at NUMERIC); INSERT INTO __drizzle_migrations (hash, created_at) VALUES ('pre-baseline', 1); CREATE TABLE bets (id TEXT);",
    );
    legacy.close();
    const before = await readFile(filename);
    expect(() => createLocalLedger(filename)).toThrow(/before the ghost-stream baseline/);
    expect(Buffer.compare(await readFile(filename), before)).toBe(0);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

it("opens a fresh database and reopens it after migrating", async () => {
  const directory = await mkdtemp(join(tmpdir(), "ghost-stream-baseline-"));
  const filename = join(directory, "ledger.sqlite");
  try {
    createLocalLedger(filename).close();
    const reopened = createLocalLedger(filename);
    reopened.close();
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
