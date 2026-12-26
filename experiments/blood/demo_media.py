#!/usr/bin/python3 -B
"""Offline demo media: python3 demo_media.py OUTPUT_FOLDER FFMPEG_BINARY

Cuts cover-N.bgra and scene-N.mp4 from the openly licensed pictures in docs/images
(credits in docs/images/CREDITS.md). Nothing is fetched.
"""

import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

IMAGES = Path(__file__).resolve().parents[2] / "docs/images"
ITEMS = 12


def artwork(item):
    """The source image and a crop that leaves out the interface around the picture."""
    if item == 0:
        return IMAGES / "watch.webp", "crop=800:450:298:96"
    row, column = divmod(item, 4)
    return IMAGES / "grid.webp", f"crop=256:144:{284 + 332 * column}:{76 + 304 * row}"


def cover(folder, item):
    """448x252 opaque BGRA pixels, top row first, with no header."""
    source, crop = artwork(item)
    return [
        "-i", source, "-vf", f"{crop},scale=448:252:flags=lanczos,format=bgra",
        "-frames:v", "1", "-f", "rawvideo", folder / f"cover-{item}.bgra",
    ]


def scene(folder, item):
    """A 15 s slow zoom into the picture, with a tone to check audio with."""
    source, crop = artwork(item)
    width, height = (1280, 720) if item == 0 else (960, 540)
    # zoompan moves in whole input pixels, so a larger input hides the steps.
    motion = (
        f"{crop},scale={2 * width}:{2 * height}:flags=lanczos,format=yuv444p,"
        "zoompan=z='1+0.22*on/450':x='iw/2-iw/zoom/2':y='ih/2-ih/zoom/2'"
        f":d=450:s={width}x{height}:fps=30"
    )
    return [
        "-i", source, "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
        "-map", "0:v", "-map", "1:a", "-vf", motion, "-t", "15",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "veryfast", "-crf", "24",
        "-threads", "3", "-c:a", "aac", folder / f"scene-{item}.mp4",
    ]


def generate(folder: Path, ffmpeg: str):
    """Fills a new or empty folder with the covers and scenes for every item."""
    folder = folder.resolve()
    folder.mkdir(parents=True, exist_ok=True)
    if any(folder.iterdir()):
        raise FileExistsError(f"{folder} is not empty; name a new folder so nothing is overwritten")

    def encode(arguments):
        command = [ffmpeg, "-nostdin", "-v", "error", "-n", "-filter_threads", "1", *arguments]
        subprocess.run(command, check=True, timeout=120)

    jobs = [make(folder, item) for item in range(ITEMS) for make in (cover, scene)]
    # A few encoders at once shorten startup without taking over the machine.
    workers = max(1, min(4, (os.cpu_count() or 1) // 4))
    with ThreadPoolExecutor(workers) as pool:
        list(pool.map(encode, jobs))


def main(arguments):
    if len(arguments) != 2:
        print("usage: python3 demo_media.py OUTPUT_FOLDER FFMPEG_BINARY", file=sys.stderr)
        return 2
    try:
        generate(Path(arguments[0]), arguments[1])
    except (OSError, subprocess.SubprocessError) as error:
        print(f"demo_media: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
