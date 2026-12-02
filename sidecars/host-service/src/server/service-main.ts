import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { startLocalService } from "./local-service";
import { ServiceLayout } from "./service-layout";
import { builtInTwitchClientId, loadRemotePort, loadServiceSettings } from "./service-settings";

/** Default owner port, clear of the checkout's production (3000/3001/5173) and worktree (3100/5174) ports. */
const defaultPort = "3090";

// Entry for the compiled service only (`bun run build:service`). Inside the executable, `import.meta.dir` is the
// bundle root holding the `--asset` trees; run from source it would point at src/server, so refuse that.
const dataDirectory = ServiceLayout.dataDirectory(process.platform, process.env, homedir());
if (!dataDirectory.ok) {
  console.error(dataDirectory.error.message);
  process.exit(1);
}
const layout = ServiceLayout.compiled(import.meta.dir, dataDirectory.value);
if (!existsSync(join(layout.migrations, "meta", "_journal.json"))) {
  console.error(
    `Embedded migrations were not found at ${layout.migrations}. Build the service with \`bun run build:service\` and run the compiled executable; use \`bun run start\` from a checkout. No database was opened.`,
  );
  process.exit(1);
}
const settings = loadServiceSettings(layout, {
  PORT: defaultPort,
  GHOST_STREAM_TWITCH_CLIENT_ID: builtInTwitchClientId,
  ...process.env,
});
if (!settings.ok) {
  console.error(settings.error.message);
  process.exit(1);
}
const remotePort = loadRemotePort(process.env, settings.value.server.PORT);
if (!remotePort.ok) {
  console.error(remotePort.error.message);
  process.exit(1);
}
await startLocalService(layout, settings.value, {
  kind: "standalone",
  registrationFile: join(dataDirectory.value, "service.json"),
  remotePort: remotePort.value,
});
