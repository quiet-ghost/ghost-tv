#!/usr/bin/python3 -I -B
"""Offline stand-ins for the provider helper processes, for tests and private harnesses only.

`fake_tools(root)` returns command prefixes that run this file in one of the roles below.
Clips come from `root/offline/scene-0.mp4`. Thumbnails come from the generated demo covers
beside it, or are drawn here when there are none. Nothing uses a network, account, keyring or
browser.
"""

import io
import json
import os
import re
import struct
import sys
import time
import zlib
from pathlib import Path

PYTHON = "/usr/bin/python3"
FFMPEG = "/usr/bin/ffmpeg"
ROLES = ("worker", "resolver", "fetcher", "twitch", "streamlink")
# Only the fake approval leaves this behind; it holds no credential.
SIGNED_IN = "fake-twitch-signed-in"
DEVICE_CODE = "FAKE-CODE"
ACCOUNT = "fixture"
APPROVAL_DELAY = 0.45
# Long enough to cancel, short enough not to linger if nothing does.
SLOW_DELAY = 10
LIMIT = 65536

VIDEOS = {
    "DemoClip001": ("Local orbit", "Fixture Studio", "0:15"),
    "DemoClip002": ("Local forest", "Fixture Studio", "0:15"),
    "DemoClip003": ("Local coast", "Fixture Studio", "0:15"),
    "DemoClip004": ("Local eclipse", "Fixture Studio", "0:15"),
}
UNPLAYABLE_VIDEO = "DemoClip004"
CHANNELS = {
    "localone": ("Local harbor", "Local One"),
    "localtwo": ("Local meadow", "Local Two"),
    "localthree": ("Local summit", "Local Three"),
    "localfour": ("Local river", "Local Four"),
    "localfive": ("Local desert", "Local Five"),
    "localsix": ("Local glacier", "Local Six"),
    "localunplayable": ("Local eclipse", "Local Offline"),
}
LISTED = ("localone", "localtwo", "localthree", "localfour", "localfive", "localsix")
UNPLAYABLE_CHANNEL = "localunplayable"
# A fixture's place here picks its demo cover, so requests never name a file.
COVER_ORDER = (*VIDEOS, *CHANNELS)
COVER_SIZE = (448, 252)
THUMBNAIL_PATHS = (
    r"vi(?:_webp)?/([A-Za-z0-9_-]{11})/[a-z]+\.(?:jpg|webp)",
    r"previews-ttv/live_user_([a-z0-9_]+)-[0-9]+x[0-9]+\.jpg",
)


def fake_tools(root: Path):
    """Tools whose every command is this file, working inside the private folder `root`."""
    # Imported here: the role processes run isolated, without the lab on their import path.
    from provider_tools import Tools

    script = str(Path(__file__).resolve())
    folder = str(Path(root).resolve())
    commands = {role: (PYTHON, "-I", "-B", script, role, folder) for role in ROLES}
    return Tools(**commands)


def emit(value):
    sys.stdout.write(json.dumps(value, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def request_line():
    value = json.loads(sys.stdin.buffer.readline(LIMIT))
    if not isinstance(value, dict):
        raise ValueError("request is not an object")
    return value


def keyword(query):
    return query.strip().casefold() if isinstance(query, str) else ""


def worker(_root, _arguments):
    request = request_line()
    identity, query = request.get("id"), keyword(request.get("query"))
    if not isinstance(identity, str) or request.get("method") != "search":
        return 2
    errors = {"blocked": "account_required", "auth": "account_required", "failed": "provider_unavailable"}
    if query in errors:
        error = {"code": errors[query], "message": "Synthetic failure."}
        emit({"id": identity, "ok": False, "error": error})
        return 0
    if query == "slow":
        time.sleep(SLOW_DELAY)
    identifiers = {
        "empty": (),
        "unplayable": (UNPLAYABLE_VIDEO,),
        "other": ("DemoClip003", "DemoClip001"),
    }.get(query, ("DemoClip001", "DemoClip002", "DemoClip003"))
    videos = []
    for video_id in identifiers:
        title, author, duration = VIDEOS[video_id]
        videos.append({
            "video_id": video_id,
            "title": title,
            "author": author,
            "duration": duration,
            "thumbnail_url": f"https://i.ytimg.com/vi/{video_id}/hqdefault.jpg",
            "metadata": "Offline fixture",
            "channel_id": None,
            "channel_avatar": None,
        })
    result = {"kind": "video_page", "videos": videos, "continuation": None}
    emit({"id": identity, "ok": True, "result": result})
    return 0


def resolver(_root, arguments):
    target = arguments[-1] if arguments else ""
    found = re.fullmatch(r"https://www\.youtube\.com/watch\?v=([A-Za-z0-9_-]{11})", target)
    if not found or found[1] not in VIDEOS or found[1] == UNPLAYABLE_VIDEO:
        return 1
    video_id = found[1]
    title, author, _duration = VIDEOS[video_id]
    emit({
        "_type": "video",
        "id": video_id,
        "title": title,
        "uploader": author,
        "duration": 15,
        "extractor": "youtube",
        "url": f"https://fixture.googlevideo.com/videoplayback?id={video_id}",
        "format_id": "18",
        "ext": "mp4",
        "protocol": "https",
        "vcodec": "avc1.64001F",
        "acodec": "mp4a.40.2",
        "width": 1280,
        "height": 720,
        "has_drm": False,
        "is_live": False,
        "live_status": "not_live",
    })
    return 0


def chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))


def picture(seed):
    """A 448x252 RGB PNG, a sun over hills, coloured by `seed` so cards can be told apart."""
    width, height, horizon = 448, 252, 170
    digest = zlib.crc32(seed.encode())
    red, green, blue = 40 + digest % 120, 40 + (digest >> 8) % 120, 90 + (digest >> 16) % 140
    center, radius = 90 + (digest >> 4) % 270, 36
    rows = bytearray()
    for y in range(height):
        if y < horizon:
            sky = bytes((red + y // 3, green + y // 3, min(255, blue + y // 4)))
        else:
            sky = bytes((red // 2, green // 2 + 30, blue // 3))
        row = bytearray(sky * width)
        reach = radius * radius - (y - 90) * (y - 90)
        if reach > 0:
            half = int(reach**0.5)
            row[(center - half) * 3 : (center + half) * 3] = bytes((250, 214, 120)) * (2 * half)
        rows += b"\0" + row
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 6))
        + chunk(b"IEND", b"")
    )


def cover(root, path):
    """The fixture's demo cover as PNG, or None when this root has none for it."""
    found = next(filter(None, (re.fullmatch(shape, path) for shape in THUMBNAIL_PATHS)), None)
    if not found or found[1] not in COVER_ORDER:
        return None
    source = root / "offline" / f"cover-{COVER_ORDER.index(found[1])}.bgra"
    if not source.is_file():
        return None
    length = COVER_SIZE[0] * COVER_SIZE[1] * 4
    with source.open("rb") as stream:
        pixels = stream.read(length + 1)
    if len(pixels) != length:
        return None
    # Imported here so that roots without covers need only the standard library.
    from PIL import Image

    encoded = io.BytesIO()
    Image.frombytes("RGB", COVER_SIZE, pixels, "raw", "BGRX").save(encoded, "PNG")
    return encoded.getvalue()


def fetcher(root, _arguments):
    config = sys.stdin.buffer.read(LIMIT).decode("utf-8", "replace")
    urls = re.findall(r"https://[^\s\"'\\]+", config)
    body = None
    if len(urls) == 1:
        host, _, path = urls[0].removeprefix("https://").partition("/")
        if host in ("i.ytimg.com", "i9.ytimg.com", "static-cdn.jtvnw.net"):
            body = cover(root, path) or picture(path)
        elif host.endswith(".googlevideo.com") and path.startswith("videoplayback"):
            body = (root / "offline" / "scene-0.mp4").read_bytes()
    if body is None:
        sys.stdout.buffer.write(b"000")
        return 6
    sys.stdout.buffer.write(body + b"200")
    sys.stdout.buffer.flush()
    return 0


def rows(logins):
    return [
        {
            "login": login,
            "title": CHANNELS[login][0],
            "author": CHANNELS[login][1],
            "metadata": "Offline fixture",
            "thumbnail": f"https://static-cdn.jtvnw.net/previews-ttv/live_user_{login}-440x248.jpg",
        }
        for login in logins
    ]


def twitch(root, _arguments):
    request = request_line()
    operation, query = request.get("op"), keyword(request.get("query"))
    marker = root / SIGNED_IN
    if operation not in ("login", "following", "streams", "search", "logout"):
        emit({"state": "error", "code": "invalid"})
        return 0
    if operation == "logout":
        marker.unlink(missing_ok=True)
        emit({"state": "signedout"})
        return 0
    if operation == "login":
        if query == "vault":
            emit({"state": "error", "code": "vault"})
            return 0
        emit({"state": "device", "code": DEVICE_CODE})
        time.sleep(APPROVAL_DELAY)
        if query in ("denied", "expired"):
            emit({"state": "error", "code": query})
            return 0
        marker.write_text(ACCOUNT)
    elif not marker.is_file():
        emit({"state": "signedout"})
        return 0

    logins = LISTED
    if operation == "streams":
        logins = tuple(reversed(LISTED))
    elif operation == "search":
        errors = {"blocked": "blocked", "auth": "auth", "failed": "offline"}
        if query in errors:
            emit({"state": "error", "code": errors[query]})
            return 0
        if query == "slow":
            time.sleep(SLOW_DELAY)
        logins = {
            "empty": (),
            "unplayable": (UNPLAYABLE_CHANNEL,),
            "other": ("localthree", "localone"),
        }.get(query, LISTED)
    emit({"state": "ready", "login": ACCOUNT, "videos": rows(logins)})
    return 0


def streamlink(root, arguments):
    target = arguments[-2] if len(arguments) >= 2 else ""
    found = re.fullmatch(r"https://www\.twitch\.tv/([a-z0-9_]{1,25})", target)
    if "--stdout" not in arguments or not found or found[1] not in LISTED:
        return 1
    clip = str(root / "offline" / "scene-0.mp4")
    command = [
        FFMPEG, "-nostdin", "-v", "quiet", "-protocol_whitelist", "file", "-re", "-i", clip,
        "-c", "copy", "-f", "mpegts", "pipe:1",
    ]
    # Replacing this process keeps the relay a single member of the group the caller stops.
    os.execve(FFMPEG, command, {"PATH": "/usr/bin:/bin", "HOME": str(root)})


def main(arguments):
    handlers = dict(zip(ROLES, (worker, resolver, fetcher, twitch, streamlink)))
    if len(arguments) < 2 or arguments[0] not in handlers:
        return 2
    root = Path(arguments[1])
    if not root.is_absolute() or not root.is_dir():
        return 2
    try:
        return handlers[arguments[0]](root, arguments[2:])
    except (OSError, ValueError):
        # A test double reports failure by status alone, like the helpers it stands in for.
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
