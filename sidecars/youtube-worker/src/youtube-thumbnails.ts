/** Only public YouTube image origins are permitted; account cookies never accompany images. */
export function isYouTubeThumbnailUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return value.length <= 2048 && url.protocol === "https:" && !url.username && !url.password
      && !url.port && /^(?:i[1-9]?\.ytimg\.com|img\.youtube\.com)$/.test(url.hostname);
  } catch {
    return false;
  }
}

/** Channel avatars and banners: YouTube's image hosts for channel art. */
export function isYouTubeImageUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return value.length <= 2048 && url.protocol === "https:" && !url.username && !url.password
      && !url.port && /^(?:yt[3-4]\.ggpht\.com|yt[3-4]\.googleusercontent\.com)$/.test(url.hostname);
  } catch {
    return false;
  }
}

/** Channel art URLs the native side may fetch (protocol-relative ones made https); anything else is dropped. */
export function youTubeImageOrNull(url: string | undefined): string | null {
  if (!url) return null;
  const absolute = url.startsWith("//") ? `https:${url}` : url;
  return isYouTubeImageUrl(absolute) ? absolute : null;
}

/** Device pixels the native side draws a channel avatar at (40 points at 2x, with room). */
const AVATAR_PX = 88;

/**
 * A channel avatar from YouTube's sizes: the smallest at least `AVATAR_PX` wide, else the
 * largest; a `=sNN` size below that is asked at `AVATAR_PX` instead (YouTube renders any).
 * Null unless the URL is on YouTube's channel-art hosts.
 */
export function selectYouTubeAvatar(candidates: readonly { url: string; width: number }[]): string | null {
  const safe = candidates.flatMap((image) => {
    const url = youTubeImageOrNull(image.url);
    return url ? [{ url, width: image.width }] : [];
  });
  const chosen = safe.filter((image) => image.width >= AVATAR_PX).toSorted((a, b) => a.width - b.width)[0]
    ?? safe.toSorted((a, b) => b.width - a.width)[0];
  if (!chosen) return null;
  return chosen.url.replace(/=s(\d+)(?=-|$)/, (size, px: string) => Number(px) < AVATAR_PX ? `=s${AVATAR_PX}` : size);
}

/** Pick a modest image rather than a maximum-resolution preview; use a public fallback for videos. */
export function selectYouTubeThumbnail(
  candidates: readonly { url: string; width: number }[],
  videoId?: string,
): string | null {
  const safe = candidates.filter((image) => isYouTubeThumbnailUrl(image.url));
  const preferred = safe.filter((image) => image.width >= 320)
    .toSorted((a, b) => a.width - b.width)[0]
    ?? safe.toSorted((a, b) => b.width - a.width)[0];
  if (preferred) return new URL(preferred.url).href;
  return videoId && /^[A-Za-z0-9_-]{11}$/.test(videoId)
    ? `https://i.ytimg.com/vi/${videoId}/mqdefault.jpg`
    : null;
}
