import { expect, it } from "bun:test";
import { createTwitchDeviceCodeSource } from "./twitch-device-code";

const scopes = ["user:read:chat", "user:write:chat"];

function recording(respond: (request: Request) => Response) {
  const requests: { url: string; form: URLSearchParams }[] = [];
  const fetcher = async (request: Request) => {
    requests.push({ url: request.url, form: new URLSearchParams(await request.clone().text()) });
    return respond(request);
  };
  return { requests, source: createTwitchDeviceCodeSource(fetcher, "public-app") };
}

it("starts a device authorization with the client ID and scopes, keeping Twitch's prefilled link", async () => {
  const { requests, source } = recording(() =>
    Response.json({
      device_code: "device-secret",
      user_code: "ABCDEFGH",
      verification_uri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH",
      expires_in: 1800,
      interval: 5,
    }),
  );
  expect(await source.start(scopes)).toEqual({
    ok: true,
    value: {
      deviceCode: "device-secret",
      userCode: "ABCDEFGH",
      verificationUri: "https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH",
      expiresInSeconds: 1800,
      intervalSeconds: 5,
    },
  });
  expect(requests[0]?.url).toBe("https://id.twitch.tv/oauth2/device");
  expect(Object.fromEntries(requests[0]?.form ?? [])).toEqual({
    client_id: "public-app",
    scopes: "user:read:chat user:write:chat",
  });
});

it("rejects verification links outside Twitch so the app never opens an arbitrary URL", async () => {
  const { source } = recording(() =>
    Response.json({
      device_code: "device-secret",
      user_code: "ABCDEFGH",
      verification_uri: "https://evil.example/activate",
      expires_in: 1800,
      interval: 5,
    }),
  );
  const result = await source.start(scopes);
  expect(result.ok).toBe(false);
});

it("reports a rejected client without exposing the response", async () => {
  const { source } = recording(() =>
    Response.json({ status: 400, message: "invalid client" }, { status: 400 }),
  );
  const result = await source.start(scopes);
  expect(result.ok).toBe(false);
  if (!result.ok) {
    expect(result.error.code).toBe("access_denied");
    expect(result.error.message).not.toContain("invalid client");
  }
});

const reply = (message: string) => () => Response.json({ status: 400, message }, { status: 400 });

it("maps each documented poll state", async () => {
  const poll = (message: string) =>
    recording(reply(message)).source.poll({ deviceCode: "d", intervalSeconds: 5 }, scopes);
  expect(await poll("authorization_pending")).toEqual({ ok: true, value: { kind: "pending" } });
  expect(await poll("slow_down")).toEqual({
    ok: true,
    value: { kind: "slow_down", intervalSeconds: 10 },
  });
  expect(await poll("access_denied")).toEqual({ ok: true, value: { kind: "denied" } });
  expect(await poll("expired_token")).toEqual({ ok: true, value: { kind: "expired" } });
  expect(await poll("invalid device code")).toEqual({ ok: true, value: { kind: "expired" } });
  expect((await poll("something new")).ok).toBe(false);
});

it("exchanges an approved device code for tokens with the device grant and no client secret", async () => {
  const { requests, source } = recording(() =>
    Response.json({
      access_token: "access1",
      refresh_token: "refresh1",
      expires_in: 14_000,
      scope: scopes,
      token_type: "bearer",
    }),
  );
  expect(await source.poll({ deviceCode: "device-secret", intervalSeconds: 5 }, scopes)).toEqual({
    ok: true,
    value: { kind: "authorized", tokens: { accessToken: "access1", refreshToken: "refresh1" } },
  });
  expect(requests[0]?.url).toBe("https://id.twitch.tv/oauth2/token");
  expect(Object.fromEntries(requests[0]?.form ?? [])).toEqual({
    client_id: "public-app",
    scopes: "user:read:chat user:write:chat",
    device_code: "device-secret",
    grant_type: "urn:ietf:params:oauth:grant-type:device_code",
  });
});

it("refreshes as a public client and treats a spent refresh token as revoked access", async () => {
  const { requests, source } = recording(() =>
    Response.json({ access_token: "access2", refresh_token: "refresh2", token_type: "bearer" }),
  );
  expect(await source.refresh("refresh1")).toEqual({
    ok: true,
    value: { accessToken: "access2", refreshToken: "refresh2" },
  });
  expect(Object.fromEntries(requests[0]?.form ?? [])).toEqual({
    client_id: "public-app",
    grant_type: "refresh_token",
    refresh_token: "refresh1",
  });

  const spent = recording(() =>
    Response.json({ status: 400, message: "Invalid refresh token" }, { status: 400 }),
  ).source;
  const result = await spent.refresh("refresh1");
  expect(result.ok).toBe(false);
  if (!result.ok) {
    expect(result.error.code).toBe("access_denied");
    expect(result.error.message).not.toContain("refresh1");
  }
});

it("reports network failures as retryable without changing any state", async () => {
  const source = createTwitchDeviceCodeSource(async () => {
    throw new Error("offline");
  }, "public-app");
  const result = await source.poll({ deviceCode: "d", intervalSeconds: 5 }, scopes);
  expect(result.ok).toBe(false);
  if (!result.ok) expect(result.error.code).toBe("request_failed");
});
