"""Anonymous YouTube search, thumbnail pixels and bounded progressive playback.

Errors are fixed codes: provider text, URLs and tool output never leave this module.
"""

import asyncio
import io
import json
import re
import unicodedata
from dataclasses import dataclass

from provider_tools import ProviderError, Tools, allowed_url, bounded, fetch

_YOUTUBE_KEY = re.compile(r"youtube:[A-Za-z0-9_-]{11}")
_TWITCH_KEY = re.compile(r"twitch:[a-z0-9_]{1,25}")
_VIDEO_ID = re.compile(r"[A-Za-z0-9_-]{11}")
_URL = re.compile(r"(?:[A-Za-z][A-Za-z0-9+.-]*://|www\.)\S*", re.IGNORECASE)
_BIDI = frozenset("\u061c\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069")

_MAX_RESULTS = 8
_SEARCH_BYTES = 2 * 1024**2
_RESOLVE_BYTES = 8 * 1024**2
_IMAGE_BYTES = 2 * 1024**2
_IMAGE_SIDE = 4096
_IMAGE_PIXELS = 8_000_000
_MEDIA_BYTES = 96 * 1024**2
_POSTER = (448, 252)

# The worker reports network trouble only as a fixed diagnostic inside its message.
_WORKER_CODES = {
    "invalid_request": "invalid",
    "account_required": "auth",
    "session_expired": "expired",
    "browser_unreadable": "auth",
    "provider_unavailable": "failed",
    "auth": "auth",
    "blocked": "blocked",
    "offline": "offline",
    "timeout": "timeout",
    "unsupported": "unsupported",
    "failed": "failed",
}


@dataclass(frozen=True)
class Item:
    key: str
    title: str
    author: str
    duration: str
    metadata: str
    thumbnail: str | None


def _plain(value: str, limit: int) -> str:
    # The input cap keeps URL matching cheap on hostile text.
    kept = []
    for char in value[:4096]:
        category = unicodedata.category(char)
        if char in _BIDI or category == "Cs":
            continue
        kept.append(" " if category in ("Cc", "Zl", "Zp") else char)
    text = " ".join(_URL.sub(" ", "".join(kept)).split())
    text = text.encode()[:limit].decode(errors="ignore").strip()
    return text or "\u2014"


def safe_item(
    key: str, title: str, author: str, duration: str, metadata: str, thumbnail: str | None
) -> Item | None:
    """Returns a wire-safe card, or None when the key or a text field is malformed."""
    if not isinstance(key, str) or not (_YOUTUBE_KEY.fullmatch(key) or _TWITCH_KEY.fullmatch(key)):
        return None
    if not all(isinstance(value, str) for value in (title, author, duration, metadata)):
        return None
    if not isinstance(thumbnail, str) or not allowed_url(thumbnail, False):
        thumbnail = None
    return Item(
        key,
        _plain(title, 512),
        _plain(author, 256),
        _plain(duration, 50),
        _plain(metadata, 300),
        thumbnail,
    )


def _query(value: str) -> str:
    if not isinstance(value, str):
        raise ProviderError("invalid")
    query = value.strip()
    if not query or any(
        char in _BIDI or unicodedata.category(char) in ("Cc", "Cs", "Zl", "Zp") for char in query
    ):
        raise ProviderError("invalid")
    # The worker counts JavaScript string length, which is UTF-16 code units.
    if len(query.encode()) > 1024 or len(query.encode("utf-16-le")) // 2 > 200:
        raise ProviderError("invalid")
    return query


def _json_object(data: bytes) -> dict:
    try:
        value = json.loads(data.decode())
    except (ValueError, RecursionError):
        raise ProviderError("failed") from None
    if not isinstance(value, dict):
        raise ProviderError("failed")
    return value


def _worker_error(error: object) -> ProviderError:
    if not isinstance(error, dict):
        return ProviderError("failed")
    code = error.get("code")
    safe = _WORKER_CODES.get(code, "failed") if isinstance(code, str) else "failed"
    message = error.get("message")
    if code == "provider_unavailable" and isinstance(message, str):
        if "Diagnostic: network" in message:
            safe = "offline"
        elif "Diagnostic: timeout" in message:
            safe = "timeout"
    return ProviderError(safe)


def _search_item(video: object) -> Item | None:
    if not isinstance(video, dict):
        return None
    video_id = video.get("video_id")
    title = video.get("title")
    if not isinstance(video_id, str) or not _VIDEO_ID.fullmatch(video_id):
        return None
    if not isinstance(title, str) or not title.strip():
        return None
    thumbnail = video.get("thumbnail_url")
    if not isinstance(thumbnail, str) or not allowed_url(thumbnail, False):
        # YouTube's public still for this same video, from a host we do fetch.
        thumbnail = f"https://i.ytimg.com/vi/{video_id}/mqdefault.jpg"
    return safe_item(
        f"youtube:{video_id}",
        title,
        video.get("author"),
        video.get("duration"),
        video.get("metadata"),
        thumbnail,
    )


async def search(tools: Tools, request: int, query: str) -> list[Item]:
    """Runs one signed-out worker search and returns at most eight real results."""
    if type(request) is not int or not 1 <= request <= 99_999_999:
        raise ProviderError("invalid")
    query = _query(query)
    if not tools.worker:
        raise ProviderError("tool")
    line = json.dumps(
        {"id": str(request), "method": "search", "query": query}, ensure_ascii=False
    ).encode() + b"\n"
    reply = _json_object(await bounded(tools.worker, line, _SEARCH_BYTES, 20.0))
    if reply.get("id") != str(request):
        raise ProviderError("failed")
    if reply.get("ok") is not True:
        raise _worker_error(reply.get("error"))
    result = reply.get("result")
    if not isinstance(result, dict) or result.get("kind") != "video_page":
        raise ProviderError("failed")
    videos = result.get("videos")
    if not isinstance(videos, list):
        raise ProviderError("failed")
    items: dict[str, Item] = {}
    for video in videos:
        item = _search_item(video)
        if item is not None:
            items.setdefault(item.key, item)
        if len(items) == _MAX_RESULTS:
            break
    return list(items.values())


def _poster(data: bytes) -> bytes:
    try:
        from PIL import Image, ImageOps
    except ImportError:
        raise ProviderError("tool") from None
    try:
        with Image.open(io.BytesIO(data), formats=("JPEG", "PNG", "WEBP")) as source:
            width, height = source.size
            # Dimensions come from the header, so this rejects before pixels are decoded.
            if max(width, height) > _IMAGE_SIDE or width * height > _IMAGE_PIXELS:
                raise ProviderError("invalid")
            cropped = ImageOps.fit(source.convert("RGBA"), _POSTER, Image.Resampling.LANCZOS)
        opaque = Image.new("RGBA", _POSTER, (0, 0, 0, 255))
        opaque.alpha_composite(cropped)
        return opaque.tobytes("raw", "BGRA")
    except ProviderError:
        raise
    except Exception:
        # Decoders raise many types on hostile input, and their text may describe it.
        raise ProviderError("invalid") from None


async def thumbnail(tools: Tools, item: Item) -> bytes:
    """Returns the card's poster as opaque 448x252 BGRA pixels."""
    if item.thumbnail is None or not allowed_url(item.thumbnail, False):
        raise ProviderError("invalid")
    data = await fetch(tools, item.thumbnail, _IMAGE_BYTES, 10.0)
    if len(data) > _IMAGE_BYTES:
        raise ProviderError("invalid")
    return await asyncio.to_thread(_poster, data)


def _progressive_url(info: dict, video_id: str) -> str:
    if info.get("id") != video_id:
        raise ProviderError("failed")
    if info.get("_type", "video") != "video" or info.get("is_live") not in (None, False):
        raise ProviderError("unsupported")
    if info.get("live_status") not in (None, "not_live", "was_live"):
        raise ProviderError("unsupported")
    if info.get("has_drm") or info.get("_has_drm"):
        raise ProviderError("unsupported")
    if any(key in info for key in ("entries", "fragments", "requested_formats", "manifest_url")):
        raise ProviderError("unsupported")
    if info.get("ext") != "mp4" or info.get("protocol") != "https":
        raise ProviderError("unsupported")
    for codec in (info.get("vcodec"), info.get("acodec")):
        if not isinstance(codec, str) or codec in ("", "none"):
            raise ProviderError("unsupported")
    size = info.get("filesize")
    if isinstance(size, int) and size > _MEDIA_BYTES:
        raise ProviderError("unsupported")
    url = info.get("url")
    if not isinstance(url, str) or not allowed_url(url, True):
        raise ProviderError("unsupported")
    return url


async def resolve(tools: Tools, key: str) -> bytes:
    """Returns one public video as a complete MP4 with audio, no larger than 96 MiB."""
    if not isinstance(key, str) or not _YOUTUBE_KEY.fullmatch(key):
        raise ProviderError("invalid")
    if not tools.resolver:
        raise ProviderError("tool")
    video_id = key.removeprefix("youtube:")
    argv = tools.resolver + (
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-cache-dir",
        "--no-playlist",
        "--no-warnings",
        "--socket-timeout",
        "8",
        "--retries",
        "0",
        # --retries leaves extractor retries on, and a JS runtime would solve challenges.
        "--extractor-retries",
        "0",
        "--no-js-runtimes",
        "-f",
        "best[ext=mp4][protocol=https]",
        "-J",
        "--",
        f"https://www.youtube.com/watch?v={video_id}",
    )
    info = _json_object(await bounded(argv, b"", _RESOLVE_BYTES, 30.0))
    data = await fetch(tools, _progressive_url(info, video_id), _MEDIA_BYTES, 90.0)
    if (
        not 16 <= len(data) <= _MEDIA_BYTES
        or data[4:8] != b"ftyp"
        or not 16 <= int.from_bytes(data[:4], "big") <= len(data)
    ):
        raise ProviderError("unsupported")
    return data
