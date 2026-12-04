import { readFileSync } from "node:fs";
import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import { SentryScrub } from "./sentry-scrub.js";

// Synthetic secrets only.
const context = { home: "/home/tester", accounts: ["Test Person", "testlogin"] };
const scrub = (text: string): string => SentryScrub.text(text, context);

// Shared with the app's scrub.rs, which runs the same cases.
const sharedCases = Schema.decodeUnknownSync(Schema.Array(Schema.Union([
  Schema.Struct({ home: Schema.NullOr(Schema.String), input: Schema.String, expected: Schema.String }),
  Schema.Struct({ home: Schema.NullOr(Schema.String), report: Schema.Unknown, expected: Schema.Unknown }),
])))(JSON.parse(readFileSync(new URL("./sentry-scrub-home-cases.json", import.meta.url), "utf8")));
const homeCases = sharedCases.filter((c) => "input" in c);
const reportCases = sharedCases.filter((c) => "report" in c);

describe("crash report scrubbing", () => {
  it("removes credential header values", () => {
    expect(scrub("Cookie: SID=abc123; HSID=def456\nnext")).toBe("Cookie: [Filtered]\nnext");
    expect(scrub("authorization: Bearer xyz789")).toBe("authorization: [Filtered]");
    expect(scrub('{"Cookie":"SAPISID=s3cr3t; a=b","x":1}')).toBe('{"Cookie":"[Filtered]","x":1}');
    expect(scrub("set-cookie=YSC=zzz; Path=/")).toBe("set-cookie=[Filtered]");
    expect(scrub("sent OAuth fakeoauthtoken1 and Bearer fake.jwt-token2")).toBe("sent OAuth [Filtered] and Bearer [Filtered]");
  });

  it("removes session cookies and tokens", () => {
    expect(scrub("SID=aaa; __Secure-3PSID=bbb; __Secure-1PSIDTS=ccc; PREF=f6=40000000"))
      .toBe("SID=[Filtered]; __Secure-3PSID=[Filtered]; __Secure-1PSIDTS=[Filtered]; PREF=f6=40000000");
    expect(scrub("auth-token=faketwitch; persistent=fake2")).toBe("auth-token=[Filtered]; persistent=[Filtered]");
    expect(scrub('{"access_token":"fakeaccess","refresh_token": "fakerefresh","expires_in":14820}'))
      .toBe('{"access_token":"[Filtered]","refresh_token": "[Filtered]","expires_in":14820}');
    expect(scrub("x-youtube-identity-token: faketok")).toBe("x-youtube-identity-token: [Filtered]");
    expect(scrub(".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tfakevalue")).toBe(".youtube.com\tTRUE\t/\tTRUE\t0\tSID\t[Filtered]");
  });

  it("keeps letters beyond ASCII before an email or URL", () => {
    expect(scrub("naïveuser@example.com")).toBe("naï[email]");
    expect(scrub("éhttps://x.googlevideo.com/v?sig=FAKE")).toBe("éhttps://x.googlevideo.com/v?[Filtered]");
  });

  it("removes secrets in escaped JSON", () => {
    expect(scrub(String.raw`body {\"access_token\":\"fakeaccess\",\"x\":1}`))
      .toBe(String.raw`body {\"access_token\":\"[Filtered]\",\"x\":1}`);
    expect(scrub(String.raw`{\"Cookie\": \"SID=fake; a=b\"}`)).toBe(String.raw`{\"Cookie\": \"[Filtered]\"}`);
    expect(scrub(String.raw`{\"token\":\"\"}`)).toBe(String.raw`{\"token\":\"\"}`);
  });

  it("leaves code paths and plain words alone", () => {
    const text = "at catalog.execute (file:///x/dist/youtube-catalog.js:10:5): token expired (tokens: 2) sid http://x.test/a?b=c";
    expect(scrub(text)).toBe(text);
    expect(scrub("a == b; key=value; PREF=x")).toBe("a == b; key=value; PREF=x");
  });

  it("strips stream URL queries and edl URLs", () => {
    expect(scrub("GET https://rr3---sn-abc.googlevideo.com/videoplayback?expire=1&sig=FAKE&ip=1.2.3.4 failed"))
      .toBe("GET https://rr3---sn-abc.googlevideo.com/videoplayback?[Filtered] failed");
    expect(scrub('"https://usher.ttvnw.net/api/channel/hls/somechannel.m3u8?sig=FAKE&token=FAKE#x"'))
      .toBe('"https://usher.ttvnw.net/api/channel/hls/somechannel.m3u8?[Filtered]"');
    expect(scrub("https://cdn.test/live/index.m3u8?t=FAKE")).toBe("https://cdn.test/live/index.m3u8?[Filtered]");
    expect(scrub("https://www.youtube.com/watch?v=abc")).toBe("https://www.youtube.com/watch?v=abc");
    expect(scrub("https://www.youtube.com/watch?v=abc&token=FAKE")).toBe("https://www.youtube.com/watch?v=abc&token=[Filtered]");
    expect(scrub("loadfile edl://!new_stream;%10%https://x.googlevideo.com/a?b=c failed")).toBe("loadfile edl://[Filtered] failed");
  });

  it("anonymises people and home folders", () => {
    expect(scrub("signed in as someone.else+tv@example.com.")).toBe("signed in as [email].");
    expect(scrub("handle @fakehandle, channel youtube.com/@Some.Channel")).toBe("handle @[handle], channel youtube.com/@[handle]");
    expect(scrub("hello Test Person (testlogin)")).toBe("hello [account] ([account])");
    expect(scrub("ghost-tv@v0.0.1 x@y")).toBe("ghost-tv@v0.0.1 x@y");
    expect(scrub("at /home/tester/dev/ghost-tv/sidecars/youtube-worker/dist/main.js:10 and /home/builder/.npm/x.js, /Users/mac/y"))
      .toBe("at ~/dev/ghost-tv/sidecars/youtube-worker/dist/main.js:10 and ~/.npm/x.js, ~/y");
    expect(scrub("/home/testerx/a /home/tester")).toBe("~/a ~");
  });

  it("scrubs reports as JSON and drops the machine's name", () => {
    const event = {
      message: "cookie: SID=fakesid",
      server_name: "my-laptop",
      release: "ghost-tv@0.0.1",
      extra: { Authorization: "Basic fakebasic", path: "/home/tester/.config/ghost-tv", count: 2 },
      breadcrumbs: [{ message: "GET https://x.googlevideo.com/v?sig=FAKE", data: { url: "https://x.test/?token=FAKE" } }],
    };
    expect(SentryScrub.report(event, context)).toEqual({
      message: "cookie: [Filtered]",
      release: "ghost-tv@0.0.1",
      extra: { Authorization: "[Filtered]", path: "~/.config/ghost-tv", count: 2 },
      breadcrumbs: [{ message: "GET https://x.googlevideo.com/v?[Filtered]", data: { url: "https://x.test/?token=[Filtered]" } }],
    });
  });

  it("scrubs span attributes by their last part", () => {
    const span = { name: "GET https://x.test/a?token=FAKE", attributes: { "http.request.header.cookie": "SID=FAKE", "url.full": "https://x.googlevideo.com/v?sig=FAKE" } };
    expect(SentryScrub.report(span, context)).toEqual({
      name: "GET https://x.test/a?token=[Filtered]",
      attributes: { "http.request.header.cookie": "[Filtered]", "url.full": "https://x.googlevideo.com/v?[Filtered]" },
    });
  });

  it.each(homeCases)("scrubs home folders: $input", (c) => {
    expect("input" in c && SentryScrub.text(c.input, { home: c.home ?? undefined, accounts: [] })).toBe(c.expected);
  });

  it.each(reportCases)("scrubs reports as the app does", (c) => {
    expect("report" in c && SentryScrub.report(c.report, { home: c.home ?? undefined, accounts: [] })).toEqual(c.expected);
  });

  it("scrubs keys as the app does, the last in code point order winning a collision", () => {
    const windows = { home: "C:\\Users\\Sample Viewer", accounts: [] };
    const report = {
      contexts: { files: { "C:\\Users\\Sample Viewer\\x": 1, "c:/users/sample viewer/x": 2, "~/x": 3, "C:\\Users\\Sample Viewer\\y": [4] } },
    };
    expect(SentryScrub.report(report, windows)).toEqual({ contexts: { files: { "~\\x": 1, "~/x": 3, "~\\y": [4] } } });
  });

  it("leaves no part of a Windows profile name anywhere in a report", () => {
    const windows = { home: "C:\\Users\\Sample Viewer", accounts: [] };
    const cookies = "C:\\Users\\Sample Viewer\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Network\\Cookies";
    const event = {
      exception: { values: [{ type: "Error", value: `SQLITE_CANTOPEN: unable to open database file ${cookies}` }] },
      breadcrumbs: [{
        category: "console",
        message: `reading c:\\users\\sample viewer\\AppData\\Local\\Google\\Chrome\\User Data\\Local State`,
        data: { arguments: [JSON.stringify({ path: cookies }), "C:/Users/Sample Viewer/AppData"] },
      }],
    };
    const log = { level: "error", message: `EBUSY: resource busy or locked, copyfile '${cookies}'`, attributes: { file: "C:\\Users\\SAMPLE~1\\AppData\\Local\\Temp\\x.db" } };
    const span = { name: "cookies", attributes: { "db.name": cookies } };
    for (const report of [event, log, span]) {
      const out = JSON.stringify(SentryScrub.report(report, windows));
      expect(out).not.toMatch(/sample|viewer/iu);
      expect(out).toContain("~");
    }
  });
});
