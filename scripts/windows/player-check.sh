#!/usr/bin/env bash
# The headless player check on Windows (Git Bash): the player as the app starts it (ghost-player's
# options), with the given libmpv and FFmpeg DLLs beside it, on Mesa's software OpenGL (pinned in
# pins.txt): the runner has no GPU, and Windows' own OpenGL 1.1 can't run the player's render path.
#
# Usage: scripts/windows/player-check.sh <headless_player.exe> <folder with the DLLs> <ffmpeg.exe>
set -euo pipefail

usage="usage: player-check.sh <headless_player.exe> <folder with the DLLs> <ffmpeg.exe>"
player=${1:?$usage}
dlls=${2:?$usage}
ffmpeg=${3:?$usage}
export MPV_SURFACE_READBACK=1 GALLIUM_DRIVER=llvmpipe

dir="${RUNNER_TEMP:?RUNNER_TEMP is not set}/player" && rm -rf "$dir" && mkdir -p "$dir"
cp "$player" "$dir/headless_player.exe"
cp "$dlls"/*.dll "$dir/"
node "$(dirname "$0")/pins.ts" "$RUNNER_TEMP/pins" mesa
7z e -y -o"$dir" "$(ls "$RUNNER_TEMP"/pins/mesa-*.7z)" x64/opengl32.dll x64/libgallium_wgl.dll >/dev/null
"$ffmpeg" -hide_banner -loglevel error -filter_complex "testsrc2=size=640x360:rate=30:duration=2[v];sine=frequency=440:duration=2[a]" \
  -map "[v]" -map "[a]" -c:v mpeg4 -q:v 5 -c:a aac "$RUNNER_TEMP/clip.mkv"
ls "$dir"
# Three tries: llvmpipe on a cold shader cache sometimes renders black (docs/development.md).
for try in 1 2 3; do
  out=$("$dir/headless_player.exe" "$(cygpath -w "$RUNNER_TEMP/clip.mkv")" --frames 30) && ok=1 || ok=
  echo "$out"
  if [ -n "$ok" ]; then
    # Which libmpv Windows loaded, as the process reports it: the one beside the exe.
    loaded=$(sed -n 's/^libmpv loaded from: //p' <<< "$out" | tr -d '\r')
    want=$(cygpath -w "$dir/libmpv-2.dll")
    if [ "${loaded,,}" != "${want,,}" ]; then echo "::error::libmpv came from '$loaded', not '$want'"; exit 1; fi
    exit 0
  fi
  echo "::warning::try $try of 3 failed"
done
exit 1
