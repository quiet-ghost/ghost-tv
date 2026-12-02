import { YTNodes } from "youtubei.js";
import type { YouTubeVideoNode } from "./youtube-live.js";
import { selectYouTubeAvatar } from "./youtube-thumbnails.js";

/**
 * The uploader's avatar on a video card, when the layout carries one: classic renderers in their
 * author's thumbnails, lockups in their metadata's decorated avatar (or a collaboration's first).
 */
export function channelAvatarOf(item: YouTubeVideoNode): string | null {
  if (item.is(YTNodes.Video, YTNodes.CompactVideo, YTNodes.GridVideo, YTNodes.PlaylistVideo)) {
    return selectYouTubeAvatar(item.author.thumbnails);
  }
  if (item.is(YTNodes.LockupView)) {
    const image = item.metadata?.image;
    const avatar = image?.is(YTNodes.DecoratedAvatarView) ? image.avatar
      : image?.is(YTNodes.AvatarStackView) ? image.avatars[0] : undefined;
    return selectYouTubeAvatar(avatar?.image ?? []);
  }
  return null;
}
