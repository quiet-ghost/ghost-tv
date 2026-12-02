import { YTNodes, type Innertube } from "youtubei.js";
import * as Schema from "effect/Schema";

/** SDK video variants shared by catalog projection and explicit live classification. */
export type YouTubeVideoNode = Awaited<ReturnType<Innertube["getHomeFeed"]>>["videos"][number];

/** A thumbnail badge's label; icon-only badges have none at runtime. */
const isBadgeText = Schema.is(Schema.String);

/** Explicit LIVE badges only: missing durations also occur on recordings and scheduled videos. */
export function isLiveVideo(item: YouTubeVideoNode): boolean {
  if (item.is(YTNodes.Video, YTNodes.GridVideo) && item.is_upcoming) return false;
  if (item.is(YTNodes.Video, YTNodes.CompactVideo, YTNodes.GridVideo)) {
    const overlay = item.thumbnail_overlays.firstOfType(YTNodes.ThumbnailOverlayTimeStatus);
    if (overlay?.style === "LIVE") return true;
    return item.is(YTNodes.Video, YTNodes.CompactVideo) && item.badges.some(
      (badge) => badge.style === "BADGE_STYLE_TYPE_LIVE_NOW" || badge.label === "LIVE",
    );
  }
  if (!item.is(YTNodes.LockupView) || !item.content_image?.is(YTNodes.ThumbnailView)) return false;
  return item.content_image.overlays.some((overlay) => {
    if (!overlay.is(YTNodes.ThumbnailOverlayBadgeView, YTNodes.ThumbnailBottomOverlayView)) return false;
    // Icon-only Home badges omit text even though the SDK declaration says it is required.
    return overlay.badges.some((badge) => {
      if (badge.badge_style === "THUMBNAIL_BADGE_STYLE_LIVE") return true;
      return isBadgeText(badge.text) && badge.text.trim().toUpperCase() === "LIVE";
    });
  });
}
