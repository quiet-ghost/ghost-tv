#!/usr/bin/env bash
# Writes what the Windows job builds from: the player's LLVM IR, test and demo media, Blood's notices.
# Blood has no Windows release, so the Linux compiler emits for Windows. Needs Linux x86-64 with clang.
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "usage: emit.sh SEED_DIR (a directory that does not exist yet)" >&2
    exit 2
fi
if [ -e "$1" ]; then
    echo "emit: $1 already exists and was left alone; pass a new directory" >&2
    exit 1
fi

# Keep an inherited compiler setup from replacing the pinned one.
unset ARGV0 BLOOD_STD_STORE BLOOD_DAEMON BLOOD_DB

lab=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p -- "$1"
seed=$(cd -- "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

# fetch URL SHA256 DEST
fetch() {
    curl --fail --silent --show-error --location --proto '=https' --retry 3 --output "$3" "$1"
    if ! echo "$2  $3" | sha256sum --check --status; then
        echo "emit: checksum mismatch for $1; it was not used. Check the pinned URL and hash" >&2
        exit 1
    fi
}

fetch https://github.com/anomalyco/blood/releases/download/v0.0.19/blood-0.0.19-linux-x86_64.tar.gz \
    1ed9c1a22f26a5de04901a0cd2ac4e5dc86fc74dc1151231d30cc01f88a1b9c8 "$work/blood.tar.gz"
# Only used to generate media; never shipped.
fetch https://files.pythonhosted.org/packages/a0/2d/43c8522a2038e9d0e7dbdf3a61195ecc31ca576fb1527a528c877e87d973/imageio_ffmpeg-0.6.0-py3-none-manylinux2014_x86_64.whl \
    c7e46fcec401dd990405049d2e2f475e2b397779df2519b544b8aab515195282 "$work/ffmpeg.whl"

# The compiler finds its std-store beside itself.
mkdir "$work/blood"
tar -xzf "$work/blood.tar.gz" -C "$work/blood"
(
    cd -- "$lab"
    "$work/blood/blood" load .
    "$work/blood/blood" build player.main --emit ir --target x86_64-pc-windows-msvc -o "$work/ir"
)
# The emitter's own bootstrap scripts are left behind: windows/build.ps1 does that job.
mkdir "$seed/ir"
cp -- "$work"/ir/*.ll "$work/ir/MANIFEST.txt" "$seed/ir/"

mkdir -p "$seed/notices/blood"
for notice in LICENSE THIRD-PARTY-NOTICES.md UNICODE-LICENSE.txt; do
    cp -- "$work/blood/$notice" "$seed/notices/blood/"
done

mkdir "$work/ffmpeg"
unzip -q -j "$work/ffmpeg.whl" imageio_ffmpeg/binaries/ffmpeg-linux-x86_64-v7.0.2 -d "$work/ffmpeg"
chmod +x "$work/ffmpeg/ffmpeg-linux-x86_64-v7.0.2"
"$work/ffmpeg/ffmpeg-linux-x86_64-v7.0.2" -nostdin -v error \
    -f lavfi -i testsrc2=size=1920x1080:rate=30 \
    -f lavfi -i sine=frequency=440:sample_rate=48000 \
    -t 15 -c:v libx264 -preset veryfast -pix_fmt yuv420p -threads 4 -c:a aac "$seed/fixture.mp4"
python3 "$lab/demo_media.py" "$seed/offline" "$work/ffmpeg/ffmpeg-linux-x86_64-v7.0.2"
