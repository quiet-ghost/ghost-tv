import { describe, expect, it } from "@effect/vitest";
import { YTNodes } from "youtubei.js";
import { isLiveVideo } from "./youtube-live.js";

describe("currently live video classification", () => {
  it("requires an explicit LIVE indicator, not a missing duration/overlay", () => {
    const base = { videoId: "00000000001", title: { simpleText: "Fixture" },
      ownerText: { runs: [{ text: "Fixture channel" }] } };
    expect(isLiveVideo(new YTNodes.Video(base))).toBe(false);
    expect(isLiveVideo(new YTNodes.Video({ ...base, thumbnailOverlays: [
      { thumbnailOverlayTimeStatusRenderer: { text: { simpleText: "LIVE" }, style: "LIVE" } },
    ] }))).toBe(true);
    expect(isLiveVideo(new YTNodes.Video({ ...base,
      upcomingEventData: { startTime: "4102444800" },
      thumbnailOverlays: [{ thumbnailOverlayTimeStatusRenderer: {
        text: { simpleText: "Upcoming" }, style: "UPCOMING" } }],
    }))).toBe(false);
  });

  it("recognizes live badges on modern lockup thumbnails", () => {
    const item = new YTNodes.LockupView({ contentId: "00000000001", contentType: "LOCKUP_CONTENT_TYPE_VIDEO",
      contentImage: { thumbnailViewModel: { image: { sources: [] }, overlays: [
        { thumbnailOverlayBadgeViewModel: { thumbnailBadges: [
          { thumbnailBadgeViewModel: { text: "LIVE", badgeStyle: "THUMBNAIL_BADGE_STYLE_LIVE" } },
        ], position: "THUMBNAIL_OVERLAY_BADGE_POSITION_BOTTOM_END" } },
      ] } } });
    expect(isLiveVideo(item)).toBe(true);
  });

  it.each(["badge", "bottom"])("keeps icon-only %s badges from aborting a page of normal videos", (kind) => {
    const badge = { thumbnailBadgeViewModel: { badgeStyle: "THUMBNAIL_BADGE_STYLE_DEFAULT",
      icon: { sources: [{ clientResource: { imageName: "MUSIC_NOTE" } }] } } };
    const overlay = kind === "badge" ? { thumbnailOverlayBadgeViewModel: {
      thumbnailBadges: [badge], position: "THUMBNAIL_OVERLAY_BADGE_POSITION_BOTTOM_END",
    } } : { thumbnailBottomOverlayViewModel: { badges: [badge] } };
    const item = new YTNodes.LockupView({ contentId: "00000000001", contentType: "LOCKUP_CONTENT_TYPE_VIDEO",
      contentImage: { thumbnailViewModel: { image: { sources: [] }, overlays: [overlay] } } });
    expect(isLiveVideo(item)).toBe(false);
  });
});
