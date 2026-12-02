import type { ServerOptions } from "vite";
import { normalizePath } from "vite";
import { resolve } from "node:path";
import type { TailnetNetwork } from "./tailnet-network.ts";

/** The API proxy keeps the original Host so the canonical-host check on Twitch login/callbacks holds. */
export function ledgerDevServerOptions(
  port: number,
  network: TailnetNetwork,
  databasePath = "data/ledger.sqlite",
  vitePort = 5173,
): ServerOptions {
  const databasePattern = normalizePath(resolve(databasePath)).replace(/([*?[\]{}()!+@])/g, "\\$1");
  const server: ServerOptions = {
    host: network.kind === "connected" ? "0.0.0.0" : "127.0.0.1",
    allowedHosts:
      network.kind === "connected" ? ["localhost", ...network.hostnames] : ["localhost"],
    port: vitePort,
    strictPort: true,
    // String shorthand rewrites Host, breaking the canonical-host check on Twitch login/callbacks.
    proxy: { "/api": { target: `http://127.0.0.1:${port}`, changeOrigin: false } },
    fs: {
      strict: true,
      // Vite can otherwise serve the database and exports outside the authenticated API.
      deny: [
        "**/.env",
        "**/.env.*",
        "**/.dev.vars",
        "**/.dev.vars.*",
        "**/*.{crt,pem,key,p12,pfx}",
        "**/.git/**",
        "**/.jj/**",
        "**/data/**",
        "**/specs/**",
        "**/*.{csv,txt,sqlite,db,md}",
        "**/*.{sqlite,db}-*",
        "**/opencode.json",
        "**/opencode.jsonc",
        databasePattern,
        `${databasePattern}-*`,
      ],
    },
  };
  return server;
}
