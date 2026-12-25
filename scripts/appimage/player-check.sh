#!/usr/bin/env bash
# The headless player check on Linux: the player as the app starts it (ghost-player's options), with
# the given libmpv and FFmpeg libraries, on Mesa's software renderer: the runner has no GPU.
#
# Usage: scripts/appimage/player-check.sh <headless_player> <folder with libmpv and FFmpeg's libraries> <ffmpeg>
set -euo pipefail

usage="usage: player-check.sh <headless_player> <folder with libmpv and FFmpeg's libraries> <ffmpeg>"
player=${1:?$usage}
libs=${2:?$usage}
ffmpeg=${3:?$usage}
export MPV_SURFACE_READBACK=1 LIBGL_ALWAYS_SOFTWARE=1
# Absolute, as ldd's listing is compared with it.
libs=$(cd "$libs" && pwd)

"$ffmpeg" -hide_banner -loglevel error -filter_complex "testsrc2=size=640x360:rate=30:duration=2[v];sine=frequency=440:duration=2[a]" \
  -map "[v]" -map "[a]" -c:v mpeg4 -q:v 5 -c:a aac "${RUNNER_TEMP:?RUNNER_TEMP is not set}/clip.mkv"
export LD_LIBRARY_PATH="$libs"
linked=$(ldd "$player" | grep -E 'libmpv|libav|libsw') || true
echo "$linked"
# No libmpv listed would leave the refusal below nothing to refuse.
if ! grep -q 'libmpv' <<< "$linked"; then
  echo "::error::ldd lists no libmpv for $player, so the check can't tell which one it loads"; exit 1
fi
if grep -v "$LD_LIBRARY_PATH" <<< "$linked"; then
  echo "::error::the check loaded libmpv or FFmpeg from outside $libs"; exit 1
fi
# Three tries: llvmpipe on a cold shader cache sometimes renders black (docs/development.md).
for try in 1 2 3; do
  "$player" "$RUNNER_TEMP/clip.mkv" --frames 30 && exit 0
  echo "::warning::try $try of 3 failed"
done
exit 1
