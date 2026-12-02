import { expect, it } from "bun:test";
import { Database } from "bun:sqlite";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLocalReadCache } from "./local-read-cache";

it("invalidates cached reads after a different SQLite connection commits", () => {
  // Two connections are necessary to exercise SQLite data_version; this database is disposable.
  const directory = mkdtempSync(join(tmpdir(), "rainbet-cache-"));
  const reader = new Database(join(directory, "fixture.sqlite"));
  reader.exec("CREATE TABLE revisions (revision INTEGER NOT NULL)");
  const writer = new Database(join(directory, "fixture.sqlite"));
  try {
    const cache = createLocalReadCache<string>(reader, 2, 100, (value) => value.length);
    cache.set("report", "before commit");
    expect(cache.get("report")).toBe("before commit");
    writer.exec("INSERT INTO revisions VALUES (1)");
    expect(cache.get("report")).toBeUndefined();
    cache.set("report", "after commit");
    expect(cache.get("report")).toBe("after commit");
  } finally {
    reader.close();
    writer.close();
    rmSync(directory, { recursive: true });
  }
});
