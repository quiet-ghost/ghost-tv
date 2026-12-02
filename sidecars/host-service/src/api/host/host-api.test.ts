import { expect, it } from "bun:test";
import { z } from "zod";
import { createOwnerAccess } from "../../server/owner-access";
import { createHostApi } from "./host-api";

const origin = "http://127.0.0.1:3090";

function setup() {
  const access = createOwnerAccess({ port: 3090, now: () => new Date("2026-11-10T12:00:00Z") });
  let shutdowns = 0;
  const app = createHostApi({
    access,
    shutdown: () => {
      shutdowns++;
    },
  });
  const owner = { Authorization: `Bearer ${access.secret}` };
  return { app, access, owner, shutdowns: () => shutdowns };
}

it("stops the service only for the owner, after answering", async () => {
  const { app, owner, shutdowns } = setup();
  const anonymous = await app.request(`${origin}/api/host/shutdown`, { method: "POST" });
  expect(anonymous.status).toBe(403);
  const stopping = await app.request(`${origin}/api/host/shutdown`, {
    method: "POST",
    headers: owner,
  });
  expect(stopping.status).toBe(202);
  expect(shutdowns()).toBe(0);
  await Bun.sleep(150);
  expect(shutdowns()).toBe(1);
});

it("requires the owner credential for host routes", async () => {
  const { app, owner } = setup();
  expect((await app.request(`${origin}/api/host/dashboard-link`, { method: "POST" })).status).toBe(
    403,
  );
  const link = await app.request(`${origin}/api/host/dashboard-link`, {
    method: "POST",
    headers: owner,
  });
  expect(link.status).toBe(200);
});

it("signs a browser in through a single-use connect link", async () => {
  const { app, owner } = setup();
  const linkResponse = await app.request(`${origin}/api/host/dashboard-link`, {
    method: "POST",
    headers: owner,
  });
  const { url } = z.object({ url: z.url() }).parse(await linkResponse.json());
  const connected = await app.request(url, { redirect: "manual" });
  expect(connected.status).toBe(303);
  expect(connected.headers.get("Location")).toBe("/");
  expect(connected.headers.get("Cache-Control")).toBe("no-store");
  const cookie = connected.headers.get("Set-Cookie")?.split(";")[0] ?? "";
  const status = await app.request(`${origin}/api/host/dashboard-link`, {
    method: "POST",
    headers: { Cookie: cookie },
  });
  expect(status.status).toBe(200);

  const reused = await app.request(url, { redirect: "manual" });
  expect(reused.status).toBe(410);
  expect(reused.headers.get("Set-Cookie")).toBeNull();
});
