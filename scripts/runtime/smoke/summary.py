"""Prints a runtime package's manifest as a Markdown summary (the workflow's step summary).

    python3 -I scripts/runtime/smoke/summary.py <name>.manifest.json
"""

import json
import sys

# mpv features ghost-tv's player depends on, or that the runtime promises (docs/runtime-builds.md).
WATCHED = [
    "gl", "egl", "wayland", "egl-wayland", "drm", "egl-drm", "dmabuf-interop-gl",
    "vaapi", "vaapi-drm", "vaapi-wayland", "cuda-hwaccel", "cuda-interop", "gl-win32",
    "gl-dxinterop", "d3d-hwaccel", "d3d9-hwaccel", "gl-dxinterop-d3d9", "d3d11", "shaderc",
    "spirv-cross", "pipewire", "pulse", "alsa", "wasapi", "x11", "lua", "javascript", "gpl",
]

for path in sys.argv[1:]:
    m = json.load(open(path))
    files = [f for f in m["files"] if "size" in f]
    size = lambda pred: sum(f["size"] for f in files if pred(f["path"]))  # noqa: E731
    libs = size(lambda p: p.endswith((".dll", ".so")) or ".so." in p)
    print(f"### {m['name']}\n")
    print(f"- FFmpeg licence: **{m['ffmpeg']['license']}**; mpv licence: **{m['mpv']['license']}**")
    print(f"- Shared libraries: {libs / 1e6:.1f} MB; whole package unpacked: {size(lambda p: True) / 1e6:.1f} MB")
    print(f"- From the system: {', '.join(m['needs_from_system']['system'])}")
    print("\n| mpv feature | built |\n| --- | --- |")
    have = set(m["mpv"]["features"])
    for feature in WATCHED:
        print(f"| {feature} | {'yes' if feature in have else 'no'} |")
    print(f"\n<details><summary>FFmpeg configuration</summary>\n\n`{m['ffmpeg']['configuration']}`\n</details>")
    print(f"<details><summary>mpv configuration</summary>\n\n`{m['mpv']['configuration']}`\n</details>\n")
