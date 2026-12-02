import { expect, it } from "bun:test";
import { createOwnerAccess } from "./owner-access";

const origin = "http://127.0.0.1:3090";

function harness() {
  let now = Date.parse("2026-11-10T12:00:00Z");
  const access = createOwnerAccess({ port: 3090, now: () => new Date(now) });
  return { access, advance: (ms: number) => (now += ms) };
}

const request = (headers: Record<string, string> = {}, url = `${origin}/api/profiles`) =>
  new Request(url, { headers });

it("accepts the registration secret as a bearer token and rejects anything else", async () => {
  const { access } = harness();
  expect(access.secret).toMatch(/^[a-f0-9]{64}$/);
  expect((await access.resolve(request({ Authorization: `Bearer ${access.secret}` }))).ok).toBe(
    true,
  );
  expect((await access.resolve(request())).ok).toBe(false);
  expect((await access.resolve(request({ Authorization: "Bearer wrong" }))).ok).toBe(false);
});

it("rejects other hostnames and origins even with the secret, so pages on other sites cannot use it", async () => {
  const { access } = harness();
  const auth = { Authorization: `Bearer ${access.secret}` };
  expect((await access.resolve(request(auth, "http://evil.example:3090/api/profiles"))).ok).toBe(
    false,
  );
  expect((await access.resolve(request({ ...auth, Origin: "https://evil.example" }))).ok).toBe(
    false,
  );
  expect((await access.resolve(request({ ...auth, Origin: origin }))).ok).toBe(true);
});

it("exchanges a connect link once for a dashboard session cookie", async () => {
  const { access } = harness();
  const link = await access.connectLink();
  const code = link.slice(`${origin}/auth/connect/`.length);
  expect(link.startsWith(`${origin}/auth/connect/`)).toBe(true);

  const session = await access.connect(code);
  if (!session) throw new Error("expected a session");
  expect(session.cookie).toMatch(
    /^ghost_stream_owner=[a-f0-9]{64}; Path=\/; HttpOnly; SameSite=Strict; Max-Age=\d+$/,
  );
  const value = session.cookie.split(";")[0] ?? "";
  expect((await access.resolve(request({ Cookie: value }))).ok).toBe(true);
  expect(await access.connect(code)).toBeNull();
});

it("expires unused connect links after five minutes", async () => {
  const { access, advance } = harness();
  const code = (await access.connectLink()).split("/").at(-1) ?? "";
  advance(5 * 60_000 + 1);
  expect(await access.connect(code)).toBeNull();
});

it("expires dashboard sessions", async () => {
  const { access, advance } = harness();
  const code = (await access.connectLink()).split("/").at(-1) ?? "";
  const session = await access.connect(code);
  const value = session?.cookie.split(";")[0] ?? "";
  advance(30 * 24 * 60 * 60_000 + 1);
  expect((await access.resolve(request({ Cookie: value }))).ok).toBe(false);
});
