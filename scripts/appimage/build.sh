#!/usr/bin/env bash
# Builds the Linux AppImage from a clean checkout, locally and in CI (docs/releasing.md).
#
# Usage: scripts/appimage/build.sh --runtime <package.tar.xz> [--app <dir>] [--out <dir>]
#   --runtime  runtime.yml's LGPL libmpv/FFmpeg package
#   --app      build-app.sh's output; without it, build-app.sh runs in Docker
#   --out      default target/appimage/dist: the AppImage, THIRD_PARTY_NOTICES.md, yt-dlp's
#              source tarball, and for Sentry ghost-tv.debug, its sources ghost-tv.src.zip and
#              worker-sourcemaps/ (the worker's bundle and maps, with their sources)
# The build in Docker takes build-app.sh's compile-time settings from the environment. A
# development version (0.0.0-dev-N) needs GHOST_TV_DEV_PUBKEY and GHOST_TV_DEV_PUBKEY_SPARE where a
# stable one needs the update keys.
# Needs node, npm, bun, cargo-about 0.9.3, curl, unzip and xz.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
repo=$PWD
here=scripts/appimage

runtime= app= out=target/appimage/dist
while [ $# -gt 0 ]; do
  case "$1" in
    --runtime) runtime=$2; shift 2 ;;
    --app) app=$2; shift 2 ;;
    --out) out=$2; shift 2 ;;
    *) echo "build.sh: unknown argument $1 (see the usage at the top of $here/build.sh)" >&2; exit 2 ;;
  esac
done
[ -f "$runtime" ] || { echo "build.sh: --runtime <package.tar.xz> is required (docs/runtime-builds.md, \"Using the artifacts\")" >&2; exit 2; }

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "build.sh: no version in Cargo.toml's [workspace.package]" >&2; exit 1; }
work=target/appimage
appdir=$work/AppDir
mkdir -p "$work" "$out"

# ── Inputs: pinned downloads, the runtime, the app ─────────────────────────────────────────
"$here/fetch.sh" "$work/downloads"
pin() { awk -v n="$1" '$1 == n { print $1 "-" $2 }' "$here/pins.txt"; }
download() { local p; p=$(pin "$1"); ls "$work/downloads/$p".*; }
# Not shipped: it gives the worker's files debug IDs and bundles the app's sources for Sentry.
sentry_cli=$(download sentry-cli) && chmod +x "$sentry_cli"

rm -rf "$work/runtime" && mkdir -p "$work/runtime"
tar -xJf "$runtime" -C "$work/runtime" --strip-components=1

if [ -z "$app" ]; then
  app=$work/app
  image=$(sed -n 's/^  MANYLINUX_IMAGE: //p' .github/workflows/runtime.yml)
  docker run --rm -v "$repo:/w" -w /w -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -e SENTRY_CLI="$sentry_cli" -e GHOST_TV_CHANNEL -e GHOST_TV_SENTRY_DSN_APP -e GHOST_TV_SENTRY_DSN_WORKER \
    -e GHOST_TV_UPDATE_PUBKEY -e GHOST_TV_UPDATE_PUBKEY_SPARE -e GHOST_TV_TOOLS_PUBKEY -e GHOST_TV_TOOLS_PUBKEY_SPARE \
    -e GHOST_TV_DEV_PUBKEY -e GHOST_TV_DEV_PUBKEY_SPARE -e GHOST_TV_CHANGE \
    "$image" "$here/build-app.sh" "$work/runtime" "$app"
fi

# ── AppDir ─────────────────────────────────────────────────────────────────────────────────
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/lib/ghost-tv/tools" "$appdir/usr/share/applications" \
  "$appdir/usr/share/metainfo" "$appdir/usr/share/licenses/ghost-tv"
licences=$appdir/usr/share/licenses/ghost-tv

install -m 0755 "$app/ghost-tv" "$appdir/usr/bin/ghost-tv"
install -m 0755 "$here/AppRun" "$appdir/AppRun"

# Only the shared libraries and their SONAME links.
cp -a "$work/runtime"/lib/*.so.* "$appdir/usr/lib/"
cp -a "$work/runtime/licenses" "$licences/runtime"
cp "$work/runtime/manifest.json" "$licences/runtime/manifest.json"
cp -a "$app/fallback" "$appdir/usr/lib/fallback"

# The YouTube worker and the Node that runs it.
npm ci --no-audit --no-fund
npm run build --workspace @ghost-tv/youtube-worker
# Debug IDs tie the shipped files to the source maps the release uploads to Sentry, whatever
# path the AppImage is mounted at. It runs after the app, its libraries and the AppDir so far are
# in place: only the worker's dist may change, so everything else built and every tracked file is
# compared before and after.
built() {
  { find "$app" "$appdir" "$work/runtime" "$work/downloads" -type f -print0; git ls-files -z; } | sort -z | xargs -0 sha256sum
  find "$app" "$appdir" "$work/runtime" -type l -printf '%p -> %l\n' | sort
}
before=$(built)
"$sentry_cli" sourcemaps inject sidecars/youtube-worker/dist
if [ "$(built)" != "$before" ]; then
  echo "build.sh: sentry-cli changed files other than the worker's dist while injecting debug IDs; nothing was packed. Don't use this build; check the sentry-cli pin. What changed:" >&2
  diff <(printf '%s\n' "$before") <(built) >&2 || true
  exit 1
fi
echo "build.sh: sentry-cli left the $(grep -c . <<< "$before") files and links already built, and the tracked files, as they were"
node "$here/worker-files.ts" "$appdir/usr/lib/ghost-tv/youtube-worker"
mkdir -p "$appdir/usr/lib/ghost-tv/node/bin" "$licences/node"
rm -rf "$work/node" && mkdir -p "$work/node"
tar -xJf "$(download node)" -C "$work/node" --strip-components=1 --wildcards '*/bin/node' '*/LICENSE'
install -m 0755 "$work/node/bin/node" "$appdir/usr/lib/ghost-tv/node/bin/node"
cp "$work/node/LICENSE" "$licences/node/LICENSE"

# The tools (their licence files stay inside their own folders).
unzip -q "$(download yt-dlp)" -d "$appdir/usr/lib/ghost-tv/tools/yt-dlp"
chmod 0755 "$appdir/usr/lib/ghost-tv/tools/yt-dlp/yt-dlp_linux"
install -m 0755 "$(download qjs)" "$appdir/usr/lib/ghost-tv/tools/qjs"
mkdir -p "$licences/quickjs-ng" && cp "$(download qjs-license)" "$licences/quickjs-ng/LICENSE"
streamlink_image=$(realpath "$(download streamlink)")
rm -rf "$work/streamlink" && mkdir -p "$work/streamlink"
chmod +x "$streamlink_image"
(cd "$work/streamlink" && "$streamlink_image" --appimage-extract >/dev/null)
mv "$work/streamlink/squashfs-root" "$appdir/usr/lib/ghost-tv/tools/streamlink"
# The shipped tools' versions: updated ones must be newer (crates/ghost-sys/src/managed.rs).
awk '$1 == "yt-dlp" || $1 == "streamlink" || $1 == "qjs" { print $1, $2 }' "$here/pins.txt" > "$appdir/usr/lib/ghost-tv/tools/versions.txt"

# Desktop entry, icons, AppStream metadata.
cp "$here/ghost-tv.desktop" "$appdir/ghost-tv.desktop"
cp "$here/ghost-tv.desktop" "$appdir/usr/share/applications/ghost-tv.desktop"
mkdir -p "$appdir/usr/share/icons" && cp -r assets/icons/hicolor "$appdir/usr/share/icons/"
cp assets/icons/hicolor/256x256/apps/ghost-tv.png "$appdir/ghost-tv.png"
ln -s ghost-tv.png "$appdir/.DirIcon"
# A development build's release is tagged dev-N, not v<version>; a test build has no release.
case "$version" in
  0.0.0-dev-*-test) release_page=releases ;;
  0.0.0-dev-*) release_page=releases/tag/dev-${version#0.0.0-dev-} ;;
  *) release_page=releases/tag/v$version ;;
esac
sed -e "s|releases/tag/v@VERSION@|$release_page|" -e "s/@VERSION@/$version/g" -e "s/@DATE@/$(date -u +%F)/g" "$here/ghost-tv.metainfo.xml" \
  > "$appdir/usr/share/metainfo/dev.quietghost.ghost_tv.metainfo.xml"
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$appdir/ghost-tv.desktop"; fi
if command -v appstreamcli >/dev/null; then appstreamcli validate --no-net --explain "$appdir/usr/share/metainfo/dev.quietghost.ghost_tv.metainfo.xml"; fi

# Licences: ghost-tv's own and the third-party notices.
cp LICENSE "$licences/LICENSE"
# Bun runs here first: the pinned official build only (bun-runtime-pins.txt).
node sidecars/youtube-worker/check-bun.ts
(cd sidecars && bun install --frozen-lockfile)
node scripts/notices.ts --out "$licences/THIRD_PARTY_NOTICES.md"

# ── Pack ───────────────────────────────────────────────────────────────────────────────────
# appimagetool runs extracted (no FUSE), with the pinned runtime and no zsync update info: the
# updater replaces the whole file.
tool=$work/appimagetool
if [ ! -x "$tool/AppRun" ]; then
  rm -rf "$tool" "$work/squashfs-root"
  tool_image=$(realpath "$(download appimagetool)")
  chmod +x "$tool_image"
  (cd "$work" && "$tool_image" --appimage-extract >/dev/null && mv squashfs-root appimagetool)
fi
image=$out/ghost-tv-$version-x86_64.AppImage
rm -f "$image"
# 128K blocks: 1M saves 12 MB but adds ~0.1 s to each yt-dlp or Streamlink start.
ARCH=x86_64 VERSION=$version "$tool/AppRun" --no-appstream --comp zstd \
  --mksquashfs-opt -Xcompression-level --mksquashfs-opt 19 \
  --runtime-file "$(download appimage-runtime)" "$appdir" "$image"

cp "$app/ghost-tv.debug" "$out/ghost-tv.debug"
rm -f "$out/ghost-tv.src.zip"
if [ -f "$app/ghost-tv.src.zip" ]; then cp "$app/ghost-tv.src.zip" "$out/ghost-tv.src.zip"; fi
node scripts/release/sourcemaps.ts sidecars/youtube-worker/dist "$out/worker-sourcemaps"
cp "$licences/THIRD_PARTY_NOTICES.md" "$out/THIRD_PARTY_NOTICES.md"
cp "$(download yt-dlp-source)" "$out/yt-dlp-$(awk '$1 == "yt-dlp-source" { print $2 }' "$here/pins.txt").tar.gz"
ls -la "$out"
