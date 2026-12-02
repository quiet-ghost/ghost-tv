// Stages the service's runtime resources and compiles the standalone executable. Run after `bun run build`.
// `--asset` embeds a folder under its own name, so migrations and the overlay build are staged side by side in one
// folder whose layout `ServiceLayout.compiled()` reads.
import { existsSync } from "node:fs";
import { cp, mkdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { serviceResourcesDirectory } from "@ghost-stream/service/server/service-layout.ts";

const staged = join("build", serviceResourcesDirectory);
const resources = [
  ["host-service/migrations", "migrations"],
  ["overlay/dist", "overlay"],
] as const;

for (const [source] of resources)
  if (!existsSync(source)) {
    console.error(`Missing ${source}. Run \`bun run build\` first; nothing was compiled.`);
    process.exit(1);
  }
await rm(staged, { recursive: true, force: true });
await mkdir(staged, { recursive: true });
for (const [source, name] of resources) await cp(source, join(staged, name), { recursive: true });

const outfile = join(
  "build",
  "service",
  process.platform === "win32" ? "ghost-stream-service.exe" : "ghost-stream-service",
);
const compile = Bun.spawn(
  [
    process.execPath,
    "build",
    "--compile",
    "host-service/src/server/service-main.ts",
    "--asset",
    staged,
    "--no-compile-autoload-dotenv",
    "--no-compile-autoload-bunfig",
    "--outfile",
    outfile,
  ],
  { stdout: "inherit", stderr: "inherit" },
);
process.exit(await compile.exited);
