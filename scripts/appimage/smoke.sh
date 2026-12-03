#!/usr/bin/env bash
# Checks a built AppImage: it starts, every linked library resolves inside it or to an allowed
# system one, nothing points at the build machine, and the tools and the worker run.
#
# Usage: scripts/appimage/smoke.sh <AppImage> [expected version]
set -euo pipefail

image=$(realpath "${1:?usage: smoke.sh <AppImage> [version]}")
expected=${2:-}
fail() { echo "::error::smoke: $*" >&2; exit 1; }
step() { echo "== $*"; }

# From the system: the excludelist's libraries and those every desktop has (docs/releasing.md).
# libva has a bundled fallback.
HOST_LIBS=" ld-linux-x86-64.so.2 libc.so.6 libm.so.6 libdl.so.2 libpthread.so.0 librt.so.1 libgcc_s.so.1
  libstdc++.so.6 libz.so.1 libEGL.so.1 libgbm.so.1 libdrm.so.2 libasound.so.2 libwayland-client.so.0
  libwayland-cursor.so.0 libwayland-egl.so.1 libfontconfig.so.1 libxkbcommon.so.0 libpulse.so.0
  libpipewire-0.3.so.0 libgnutls.so.30 libva.so.2 libva-drm.so.2 libva-wayland.so.2"
HOST_LIBS=" $(echo $HOST_LIBS) "

step "starts: --version"
if out=$("$image" --version 2>&1); then mode=mounted
elif out=$(APPIMAGE_EXTRACT_AND_RUN=1 "$image" --version 2>&1); then mode="extract-and-run (no FUSE here)"
else fail "the AppImage didn't start: $out"
fi
echo "$out ($mode)"
case "$out" in "ghost-tv $expected"*) ;; *) fail "--version printed '$out', expected 'ghost-tv $expected…'" ;; esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
(cd "$work" && "$image" --appimage-extract >/dev/null)
root=$work/squashfs-root
lib=$root/usr/lib/ghost-tv

step "libraries: every NEEDED resolves inside the AppImage or to an allowed system library"
elfs=$(cd "$root" && find usr/bin usr/lib -maxdepth 1 -type f \( -name 'ghost-tv' -o -name '*.so*' \); echo usr/lib/ghost-tv/node/bin/node)
from_system=
for elf in $elfs; do
  path=$root/$elf
  runpath=$(readelf -d "$path" | sed -n 's/.*(RUNPATH).*\[\(.*\)\]/\1/p; s/.*(RPATH).*\[\(.*\)\]/\1/p')
  for entry in ${runpath//:/ }; do
    case "$entry" in '$ORIGIN'*) ;; *) fail "$elf has RUNPATH $entry, outside the AppImage" ;; esac
  done
  for needed in $(readelf -d "$path" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'); do
    if [ -e "$root/usr/lib/$needed" ]; then continue; fi
    case "$HOST_LIBS" in *" $needed "*) from_system="$from_system $needed" ;; *) fail "$elf needs $needed, which is neither in the AppImage nor an allowed system library" ;; esac
  done
  missing=$(LD_LIBRARY_PATH="$root/usr/lib/fallback/va" ldd "$path" 2>&1 | grep 'not found' || true)
  [ -z "$missing" ] || fail "$elf: $missing"
done
echo "checked $(echo "$elfs" | wc -w) files; they take from the system:" $(echo $from_system | tr ' ' '\n' | sort -u)

step "no build machine paths in what the app reads at run time"
for file in "$root/AppRun" "$root/ghost-tv.desktop" "$root"/usr/share/metainfo/*.xml; do
  if grep -q -E '/(home|w|github|runner)/' "$file"; then fail "$file names a build machine path"; fi
done

step "AppRun: an update's restart doesn't keep the old mount's paths; your own settings stay"
fake=$work/fake
mkdir -p "$fake/usr/bin" && cp "$root/AppRun" "$fake/AppRun"
printf '#!/bin/sh\nenv\n' > "$fake/usr/bin/ghost-tv" && chmod +x "$fake/usr/bin/ghost-tv"
env=$(GHOST_TV_APPDIR=/tmp/.mount_old GHOST_TV_WORKER=/tmp/.mount_old/usr/lib/ghost-tv/youtube-worker/dist/main.js \
  GHOST_TV_YTDLP=/opt/yt-dlp "$fake/AppRun")
case "$env" in *"GHOST_TV_WORKER=$fake/usr/lib/ghost-tv/youtube-worker/dist/main.js"*) ;; *) fail "AppRun kept the old mount's worker" ;; esac
case "$env" in *"GHOST_TV_YTDLP=/opt/yt-dlp"*) ;; *) fail "AppRun dropped a GHOST_TV_YTDLP set by hand" ;; esac
echo "ok"

step "tools"
"$lib/tools/yt-dlp/yt-dlp_linux" --version
"$lib/tools/streamlink/AppRun" --version
"$lib/tools/qjs" -e 'console.log("qjs ok")'
"$lib/node/bin/node" --version

step "YouTube worker: starts with reports off and on; the Sentry CLI packages aren't shipped"
leaked=$(find "$lib/youtube-worker/node_modules" -type d \( -path '*/node_modules/sentry' -o -path '*/node_modules/@sentry/bundler-plugins' \))
[ -z "$leaked" ] || fail "these must not ship: $leaked"
worker=$lib/youtube-worker/dist
# Sentry finds each file's uploaded source map by this ID (build.sh injects it).
for js in "$worker"/*.js; do
  id=$(sed -n 's|^//# debugId=||p' "$js")
  [ -n "$id" ] && grep -q "\"debugId\":\"$id\"" "$js.map" \
    || fail "$(basename "$js") has no debug ID matching its source map, so Sentry can't map the worker's reports. build.sh runs \`sentry-cli sourcemaps inject\`; check its output."
done
reply=$(echo '{}' | GHOST_TV_SENTRY=off "$lib/node/bin/node" "$worker/main.js" 2>&1) || fail "the worker failed with reports off: $reply"
echo "off: $reply"
reply=$(echo '{}' | GHOST_TV_SENTRY=on SENTRY_DSN_WORKER=https://public@o0.ingest.sentry.io/0 GHOST_TV_SENTRY_RELEASE=smoke \
  GHOST_TV_SENTRY_ENVIRONMENT=release "$lib/node/bin/node" --import "$worker/instrument.js" "$worker/main.js" 2>&1) \
  || fail "the worker failed with reports on: $reply"
case "$reply" in *'"ok":false'*) echo "on: $reply" ;; *) fail "the worker with reports on answered: $reply" ;; esac

step "desktop integration"
for file in ghost-tv.desktop .DirIcon usr/share/applications/ghost-tv.desktop usr/share/metainfo/dev.quietghost.ghost_tv.metainfo.xml \
  usr/share/icons/hicolor/256x256/apps/ghost-tv.png usr/share/licenses/ghost-tv/THIRD_PARTY_NOTICES.md usr/share/licenses/ghost-tv/LICENSE; do
  [ -e "$root/$file" ] || fail "$file is missing"
done

echo "smoke: all checks passed"
