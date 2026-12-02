import { expect, it } from "bun:test";
import { createServer } from "vite";
import { z } from "zod";
import { createDevNetworkAccess } from "./dev-network-access";
import { ledgerDevServerOptions } from "./dev-server-options";

it("allows localhost while rejecting an unlisted destination even with a forged Host header", async () => {
  const server = await createServer({
    configFile: false,
    logLevel: "silent",
    appType: "custom",
    optimizeDeps: { noDiscovery: true, include: [] },
    server: { host: "0.0.0.0", port: 0, watch: null },
    plugins: [createDevNetworkAccess({ kind: "disabled" })],
  });
  server.middlewares.use((_request, response) => response.end("ledger dev access"));
  try {
    await server.listen();
    const address = z.object({ port: z.number() }).parse(server.httpServer?.address());
    const allowed = await fetch(`http://127.0.0.1:${address.port}`);
    expect(await allowed.text()).toBe("ledger dev access");
    await expect(
      fetch(`http://127.0.0.2:${address.port}`, {
        headers: { Host: "localhost" },
        signal: AbortSignal.timeout(2000),
      }),
    ).rejects.toThrow();
  } finally {
    await server.close();
  }
});

it("preserves browser Host and Origin through the real API proxy for Twitch OAuth checks", async () => {
  const upstream = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (request) =>
      Response.json({ host: new URL(request.url).host, origin: request.headers.get("Origin") }),
  });
  const server = await createServer({
    configFile: false,
    logLevel: "silent",
    appType: "custom",
    optimizeDeps: { noDiscovery: true, include: [] },
    server: {
      ...ledgerDevServerOptions(
        Number(upstream.url.port),
        { kind: "disabled" },
        "data/test.sqlite",
        0,
      ),
      watch: null,
    },
    plugins: [createDevNetworkAccess({ kind: "disabled" })],
  });
  const forwardedSchema = z.object({ host: z.string(), origin: z.string().nullable() });
  try {
    await server.listen();
    const address = z.object({ port: z.number() }).parse(server.httpServer?.address());
    const origin = `http://localhost:${address.port}`;
    const connect = await fetch(`${origin}/api/twitch/connect`, {
      method: "POST",
      headers: { Origin: origin },
    });
    expect(forwardedSchema.parse(await connect.json())).toEqual({
      host: new URL(origin).host,
      origin,
    });
    const callback = await fetch(`${origin}/api/twitch/callback?code=fixture&state=fixture`);
    expect(forwardedSchema.parse(await callback.json())).toEqual({
      host: new URL(origin).host,
      origin: null,
    });
    const foreign = await fetch(`${origin}/api/twitch/connect`, {
      method: "POST",
      headers: { Origin: "https://untrusted.example" },
    });
    expect(forwardedSchema.parse(await foreign.json())).toEqual({
      host: new URL(origin).host,
      origin: "https://untrusted.example",
    });
  } finally {
    await server.close();
    await upstream.stop(true);
  }
});
