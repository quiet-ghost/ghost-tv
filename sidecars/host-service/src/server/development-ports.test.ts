import { expect, it } from "bun:test";
import { checkDevelopmentPorts } from "./development-ports";

it("reports every occupied dev port without interrupting the existing services", async () => {
  const api = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: () => new Response("existing API"),
  });
  const overlay = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: () => new Response("existing source"),
  });
  try {
    const apiPort = api.port;
    const overlayPort = overlay.port;
    if (apiPort === undefined || overlayPort === undefined)
      throw new Error("Expected TCP fixture ports");
    const result = await checkDevelopmentPorts([
      { name: "API", port: apiPort },
      { name: "OBS source", port: overlayPort },
    ]);
    expect(result.ok).toBe(false);
    if (result.ok) throw new Error("Occupied ports were accepted");
    expect(result.error.message).toContain(`API (${api.port})`);
    expect(result.error.message).toContain(`OBS source (${overlay.port})`);
    expect(result.error.message).toContain("bun run dev");
    expect(await (await fetch(api.url)).text()).toBe("existing API");
    expect(await (await fetch(overlay.url)).text()).toBe("existing source");
  } finally {
    await Promise.all([api.stop(true), overlay.stop(true)]);
  }
});

it("releases an available dev port after checking it", async () => {
  const reservation = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: () => new Response("fixture"),
  });
  const port = reservation.port;
  await reservation.stop(true);
  if (port === undefined) throw new Error("Expected a TCP fixture port");
  expect((await checkDevelopmentPorts([{ name: "fixture", port }])).ok).toBe(true);
  const rebound = Bun.serve({ hostname: "127.0.0.1", port, fetch: () => new Response("rebound") });
  try {
    expect(await (await fetch(rebound.url)).text()).toBe("rebound");
  } finally {
    await rebound.stop(true);
  }
});
