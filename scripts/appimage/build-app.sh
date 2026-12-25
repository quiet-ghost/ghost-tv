#!/usr/bin/env bash
# Builds the viewer's release binary in the manylinux_2_28 container (glibc 2.28, like the runtime).
#
# Usage (in the container): scripts/appimage/build-app.sh <runtime-dir> <out-dir> [--test-build <name> <version>]
# Writes ghost-tv (stripped), ghost-tv.debug and fallback/va, and with SENTRY_CLI (a sentry-cli
# binary) ghost-tv.src.zip, the sources ghost-tv.debug names. Builds in GHOST_TV_SENTRY_DSN_APP,
# GHOST_TV_SENTRY_DSN_WORKER, GHOST_TV_UPDATE_PUBKEY, GHOST_TV_UPDATE_PUBKEY_SPARE,
# GHOST_TV_DEV_PUBKEY, GHOST_TV_DEV_PUBKEY_SPARE (a 0.0.0-dev-N version needs these two instead of
# the update keys), GHOST_TV_CHANGE, GHOST_TV_TOOLS_PUBKEY, GHOST_TV_TOOLS_PUBKEY_SPARE and
# GHOST_TV_CHANNEL when set. HOST_UID/HOST_GID own the outputs (the container runs as root).
#
# --test-build writes only <out-dir>/<name> (stripped): the update check's build, the same but for
# debug assertions and less optimisation in the app's crate (update-builds.ts). It must answer
# --version with <version>.
set -euo pipefail

usage="usage: build-app.sh <runtime-dir> <out-dir> [--test-build <name> <version>]"
runtime=$(realpath "${1:?$usage}")
out=${2:?$usage}
test_name=
if [ "${3:-}" = --test-build ]; then
  test_name=${4:?$usage}
  test_version=${5:?$usage}
fi
mkdir -p "$out"
out=$(realpath "$out")
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

# rustup, pinned; the toolchain comes from rust-toolchain.toml.
RUSTUP_VERSION=1.28.2
RUSTUP_SHA256=20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c
export CARGO_HOME=${CARGO_HOME:-$PWD/target/appimage/cargo-home}
export RUSTUP_HOME=${RUSTUP_HOME:-$PWD/target/appimage/rustup-home}
export PATH="$CARGO_HOME/bin:$PATH"
if ! command -v rustup >/dev/null; then
  # rustup-init knows itself by its file name.
  init=$(mktemp -d)/rustup-init
  curl -sSfL --retry 3 -o "$init" "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/x86_64-unknown-linux-gnu/rustup-init"
  echo "$RUSTUP_SHA256  $init" | sha256sum -c --quiet -
  chmod +x "$init"
  "$init" -y --no-modify-path --profile minimal --default-toolchain none
  rm -rf "$(dirname "$init")"
fi
toolchain=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
rustup toolchain install "$toolchain" --profile minimal

# Link names for libEGL and libxkbcommon (the libraries come from the user's system), and libva
# for the fallback.
dnf install -y -q libglvnd-devel libxkbcommon-devel libva
# A test build also runs here (--version), so it needs what libmpv takes from the system.
if [ -n "$test_name" ]; then
  dnf install -y -q libdrm mesa-libgbm libglvnd-egl fontconfig pulseaudio-libs pipewire-libs alsa-lib gnutls \
    libwayland-client libwayland-cursor libwayland-egl
fi

# A build id lets Sentry match the stripped binary to its debug file.
export RUSTFLAGS="-L native=$runtime/lib -C link-arg=-Wl,-rpath,\$ORIGIN/../lib -C link-arg=-Wl,--build-id=sha1"
export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$PWD/target/appimage/cargo}
profile=()
if [ -n "$test_name" ]; then
  profile=(--config profile.release.package.ghost-tv.debug-assertions=true --config profile.release.package.ghost-tv.opt-level=1)
fi
cargo build --release --locked -p ghost-tv --no-default-features "${profile[@]}"

bin="$CARGO_TARGET_DIR/release/ghost-tv"
# Run in the container as root; the host's user owns what's left.
own() {
  if [ -n "${HOST_UID:-}" ]; then
    chown -R "$HOST_UID:${HOST_GID:-$HOST_UID}" "$out" target/appimage
    chown "$HOST_UID:${HOST_GID:-$HOST_UID}" target
  fi
}
if [ -n "$test_name" ]; then
  objcopy --strip-all "$bin" "$out/$test_name"
  chmod 0755 "$out/$test_name"
  own
  said=$(LD_LIBRARY_PATH="$runtime/lib" "$out/$test_name" --version)
  [ "$said" = "ghost-tv $test_version (dev)" ] \
    || { echo "build-app.sh: $test_name --version printed '$said', expected 'ghost-tv $test_version (dev)'" >&2; exit 1; }
  echo "$said"
  exit 0
fi
objcopy --only-keep-debug --compress-debug-sections=zlib "$bin" "$out/ghost-tv.debug"
objcopy --strip-all --add-gnu-debuglink="$out/ghost-tv.debug" "$bin" "$out/ghost-tv"
chmod 0755 "$out/ghost-tv"
chmod 0644 "$out/ghost-tv.debug"
# Sentry shows these lines beside a crash's frames. Bundled here, where the paths the debug info
# names exist; std's are left out (no rust-src).
rm -f "$out/ghost-tv.src.zip"
if [ -n "${SENTRY_CLI:-}" ]; then
  # It runs beside the binary that ships, which it must leave as it was.
  before=$(sha256sum "$out/ghost-tv" "$out/ghost-tv.debug")
  "$SENTRY_CLI" debug-files bundle-sources "$out/ghost-tv.debug"
  if [ "$(sha256sum "$out/ghost-tv" "$out/ghost-tv.debug")" != "$before" ]; then
    echo "build-app.sh: sentry-cli changed ghost-tv or ghost-tv.debug while bundling sources; nothing was packed. Don't use this build; check the sentry-cli pin." >&2
    exit 1
  fi
fi

# The fallback libva is the one FFmpeg and libmpv are built against. AppRun uses it only where the
# system has none: an older libva can't load newer VA-API drivers.
rm -rf "$out/fallback" && mkdir -p "$out/fallback/va"
cp -a /usr/lib64/libva.so.2* /usr/lib64/libva-drm.so.2* /usr/lib64/libva-wayland.so.2* "$out/fallback/va/"
cp /usr/share/licenses/libva/COPYING "$out/fallback/va/COPYING"
rpm -q libva > "$out/fallback/va/VERSION"
own
ls -la "$out"
