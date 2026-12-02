import { describe, expect, it } from "@effect/vitest";
import { YTNodes } from "youtubei.js";
import { channelAvatarOf } from "./youtube-channel-avatar.js";
import { selectYouTubeAvatar } from "./youtube-thumbnails.js";

const avatar = (url: string, width = 68) => ({ url, width, height: width });

describe("channel avatars on video cards", () => {
  it("reads a lockup's decorated avatar and a classic renderer's author thumbnail", () => {
    const lockup = new YTNodes.LockupView({ contentId: "00000000001", contentType: "LOCKUP_CONTENT_TYPE_VIDEO",
      metadata: { lockupMetadataViewModel: { title: { content: "Fixture" },
        image: { decoratedAvatarViewModel: { avatar: { avatarViewModel: {
          image: { sources: [avatar("https://yt3.ggpht.com/lockup=s68-c-k-c0x00ffffff-no-rj")] } } } } } } } });
    expect(channelAvatarOf(lockup)).toBe("https://yt3.ggpht.com/lockup=s88-c-k-c0x00ffffff-no-rj");

    const video = new YTNodes.Video({ videoId: "00000000001", title: { simpleText: "Fixture" },
      ownerText: { runs: [{ text: "Fixture channel" }] },
      channelThumbnailSupportedRenderers: { channelThumbnailWithLinkRenderer: {
        thumbnail: { thumbnails: [avatar("https://yt3.ggpht.com/video=s68-c-k")] } } } });
    expect(channelAvatarOf(video)).toBe("https://yt3.ggpht.com/video=s88-c-k");
  });

  it("is null when the card has no avatar", () => {
    const lockup = new YTNodes.LockupView({ contentId: "00000000001", contentType: "LOCKUP_CONTENT_TYPE_VIDEO" });
    expect(channelAvatarOf(lockup)).toBeNull();
    const video = new YTNodes.Video({ videoId: "00000000001", title: { simpleText: "Fixture" } });
    expect(channelAvatarOf(video)).toBeNull();
  });
});

describe("selectYouTubeAvatar", () => {
  it("prefers the smallest image sharp at the drawn size, else the largest", () => {
    expect(selectYouTubeAvatar([avatar("https://yt3.ggpht.com/a=s176", 176), avatar("https://yt3.ggpht.com/a=s88", 88)]))
      .toBe("https://yt3.ggpht.com/a=s88");
    expect(selectYouTubeAvatar([avatar("https://yt3.ggpht.com/a=s48", 48), avatar("https://yt3.ggpht.com/a=s68", 68)]))
      .toBe("https://yt3.ggpht.com/a=s88");
    expect(selectYouTubeAvatar([avatar("https://yt3.googleusercontent.com/b", 68)])).toBe("https://yt3.googleusercontent.com/b");
  });

  it("drops images off YouTube's channel-art hosts", () => {
    expect(selectYouTubeAvatar([avatar("https://evil.example/a=s68"), avatar("http://yt3.ggpht.com/a")])).toBeNull();
    expect(selectYouTubeAvatar([avatar("//yt3.ggpht.com/a=s68")])).toBe("https://yt3.ggpht.com/a=s88");
  });
});
