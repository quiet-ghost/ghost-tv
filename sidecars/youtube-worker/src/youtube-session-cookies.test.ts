import { describe, expect, it } from "@effect/vitest";
import { SessionExpired } from "./worker-errors.js";
import { YouTubeSessionCookies } from "./youtube-session-cookies.js";

describe("remembered YouTube session renewal", () => {
  it("uses refreshed root cookies and a new authorization hash on the next request", async () => {
    const original = "SAPISID=synthetic-original; SID=synthetic-session";
    const requests: Request[] = [];
    const session = new YouTubeSessionCookies(original, async (input, init) => {
      requests.push(new Request(input, init));
      return Response.json({ responseContext: { mainAppWebResponseContext: { loggedOut: false } } },
        { headers: requests.length === 1 ? {
          "Set-Cookie": "SAPISID=synthetic-renewed; Domain=youtube.com; Path=/; Secure; HttpOnly",
        } : {} });
    });
    const options = { headers: { Cookie: original, Authorization: "old-hash" } };
    await session.fetch("https://www.youtube.com/youtubei/v1/browse", options);
    expect(session.header()).toContain("SAPISID=synthetic-renewed");
    expect(session.header()).not.toContain("synthetic-original");
    await session.fetch("https://www.youtube.com/youtubei/v1/browse", options);
    expect(requests[1]?.headers.get("Cookie")).toContain("SAPISID=synthetic-renewed");
    expect(requests[1]?.headers.get("Authorization")).toMatch(/^SAPISIDHASH /);
    expect(requests[1]?.headers.get("Authorization")).not.toBe(requests[0]?.headers.get("Authorization"));
  });

  it("does not treat anonymous bootstrap as expiration or overwrite saved cookies on rejection", async () => {
    const original = "SAPISID=synthetic-original; SID=synthetic-session";
    const session = new YouTubeSessionCookies(original, async () => Response.json({
      responseContext: { mainAppWebResponseContext: { loggedOut: true } },
    }, { headers: { "Set-Cookie": "SAPISID=; Max-Age=0; Path=/; Secure" } }));
    await session.fetch("https://www.youtube.com/youtubei/v1/config");
    await expect(session.fetch("https://www.youtube.com/youtubei/v1/browse", {
      headers: { Cookie: original },
    })).rejects.toBeInstanceOf(SessionExpired);
    expect(session.header()).toBe(original);
  });
});
