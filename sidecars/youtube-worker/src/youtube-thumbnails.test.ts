import { describe, expect, it } from "@effect/vitest";
import { isYouTubeImageUrl, isYouTubeThumbnailUrl, selectYouTubeThumbnail } from "./youtube-thumbnails.js";

describe("public thumbnail metadata", () => {
  it("prefers a modest thumbnail instead of the largest image", () => {
    const url = selectYouTubeThumbnail([
      { width: 1920, url: "https://i.ytimg.com/vi/example/maxresdefault.jpg" },
      { width: 320, url: "https://i.ytimg.com/vi/example/mqdefault.jpg" },
    ]);
    expect(url).toBe("https://i.ytimg.com/vi/example/mqdefault.jpg");
  });

  it.each([
    "http://i.ytimg.com/a.jpg", "file:///tmp/image.jpg",
    "https://i.ytimg.com.evil.example/a.jpg", "https://user:secret@i.ytimg.com/a.jpg",
    "https://127.0.0.1/a.jpg", "https://i.ytimg.com:444/a.jpg",
  ])("rejects non-public or credentialed image origins", (url) => {
    expect(isYouTubeThumbnailUrl(url)).toBe(false);
  });
});

describe("isYouTubeImageUrl", () => {
  it("accepts YouTube's channel-art hosts only", () => {
    expect(isYouTubeImageUrl("https://yt3.ggpht.com/abc=s176-c-k")).toBe(true);
    expect(isYouTubeImageUrl("https://yt3.googleusercontent.com/banner=w2560")).toBe(true);
    expect(isYouTubeImageUrl("http://yt3.ggpht.com/abc")).toBe(false);
    expect(isYouTubeImageUrl("https://yt3.ggpht.com.evil.example/abc")).toBe(false);
    expect(isYouTubeImageUrl("https://user:pw@yt3.ggpht.com/abc")).toBe(false);
    expect(isYouTubeImageUrl("not a url")).toBe(false);
  });
});
