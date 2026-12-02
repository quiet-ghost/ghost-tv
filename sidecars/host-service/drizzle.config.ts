import { defineConfig } from "drizzle-kit";

// drizzle-kit resolves these from the working directory; `bun run db:generate` runs it in host-service.
export default defineConfig({
  dialect: "sqlite",
  schema: "./src/storage/ledger-schema.ts",
  out: "./migrations",
});
