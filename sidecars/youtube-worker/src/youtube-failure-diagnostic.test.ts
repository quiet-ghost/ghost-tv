import { describe, expect, it } from "@effect/vitest";
import { describeYouTubeFailure } from "./youtube-failure-diagnostic.js";

describe("credential-safe YouTube failure diagnostics", () => {
  it("does not copy raw messages, custom names, URL parameters or arbitrary filenames", () => {
    const error = new TypeError("synthetic-private-response-body");
    error.name = "synthetic-private-account-name";
    error.stack = "synthetic-private-response-body\n"
      + "    at request (https://example.invalid/?cookie=synthetic-private-token:5:3)\n"
      + "    at parse (file:///home/private/node_modules/youtubei.js/dist/src/parser/classes/PrivateAccountName.js:123:9)";
    expect(describeYouTubeFailure(error)).toBe("type_error/youtubei:123");
  });

  it("identifies known adapter locations on Windows without exposing the user's path", () => {
    const error = new TypeError("synthetic-private-provider-detail");
    error.stack = "TypeError: synthetic-private-provider-detail\n"
      + "    at project (C:\\Users\\PrivateName\\worker\\dist\\youtube-catalog.js:245:18)";
    expect(describeYouTubeFailure(error)).toBe("type_error/youtube-catalog:245");
  });

  it("identifies adapter locations in the source tree's sidecars/youtube-worker folder", () => {
    const error = new TypeError("fetch failed");
    error.stack = "TypeError: fetch failed\n"
      + "    at fetch (/home/private/dev/ghost-tv/sidecars/youtube-worker/dist/youtube-fetch.js:10:5)";
    expect(describeYouTubeFailure(error)).toBe("network/youtube-fetch:10");
  });

  it.each(["synthetic-private-token", { message: "synthetic-private-token" }, null])(
    "does not inspect or stringify a non-Error thrown value",
    (error) => expect(describeYouTubeFailure(error)).toBe("unknown"),
  );
});
