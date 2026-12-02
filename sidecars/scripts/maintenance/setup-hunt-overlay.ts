import { fileURLToPath } from "node:url";
import { writeHuntOverlayEnvironment } from "@ghost-stream/service/server/hunt-overlay-setup.ts";
import { serverSettingsSchema } from "@ghost-stream/service/server/server-settings.ts";

const publicOrigin = process.argv[2];
if (!publicOrigin || publicOrigin === "--help" || process.argv.length !== 3) {
  console.log("Usage: bun run overlay:setup https://overlay.your-domain.example");
  console.log(
    "Creates private data/hunt-overlay.env without overwriting an existing file. Does not publish DNS or start the app.",
  );
  process.exit(publicOrigin === "--help" ? 0 : 1);
}
const environment = {
  HUNT_OVERLAY_PUBLIC_ORIGIN: publicOrigin,
  HUNT_OVERLAY_PORT: process.env["HUNT_OVERLAY_PORT"] ?? "3001",
  HUNT_OVERLAY_KEY:
    process.env["HUNT_OVERLAY_KEY"] ??
    Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString("hex"),
};
const configuration = serverSettingsSchema.safeParse({ ...process.env, ...environment });
if (!configuration.success) {
  console.error(configuration.error.issues.map((issue) => issue.message).join("\n"));
  process.exit(1);
}
const result = await writeHuntOverlayEnvironment(
  fileURLToPath(new URL("../../data/hunt-overlay.env", import.meta.url)),
  environment,
);
if (!result.ok) {
  console.error(result.error.message);
  process.exit(1);
}
console.log(
  `Prepared data/hunt-overlay.env for ${result.value.publicOrigin} on loopback port ${result.value.port}.`,
);
console.log(
  "Restart the existing dev process with: bun run dev (saved overlay settings load automatically)",
);
console.log(
  "Then open Widgets, choose the widget owner, and generate its URL. Publish the Cloudflare Tunnel route to activate remote access.",
);
