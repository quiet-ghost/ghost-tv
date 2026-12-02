import { basename } from "node:path";
import { createLedgerApi } from "@ghost-stream/service/api/ledger-api.ts";
import { createFrankfurterFxSource } from "@ghost-stream/service/adapters/fx/frankfurter-fx.ts";
import { createLocalLedger } from "@ghost-stream/service/storage/local-ledger.ts";
import { localServerSettings } from "@ghost-stream/service/server/local-settings.ts";
import { LedgerResult } from "@ghost-stream/domain/ledger-result.ts";
import { LedgerActor, ledgerProfileIdSchema } from "@ghost-stream/domain/ledger-profile.ts";

const filename = process.argv.at(2);
const profile = ledgerProfileIdSchema.safeParse(process.argv.at(3)?.toLowerCase());
if (!filename || !profile.success) {
  console.error('Usage: bun run import:csv "/path/to/bets.csv" owner');
  process.exit(2);
}
const database = createLocalLedger(localServerSettings.DB_PATH);
const now = () => new Date();
try {
  const app = createLedgerApi({
    ledger: database.ledger,
    fx: database.fx,
    fxSource: createFrankfurterFxSource(fetch, now),
    now,
    resolveActor: async () => LedgerResult.ok(LedgerActor.owner),
  });
  const body = new FormData();
  body.set("profile", profile.data);
  body.set("file", new File([await Bun.file(filename).arrayBuffer()], basename(filename)));
  const response = await app.request("/api/imports", { method: "POST", body });
  console.log(JSON.stringify(await response.json(), null, 2));
  process.exitCode = response.ok ? 0 : 1;
} finally {
  database.close();
}
