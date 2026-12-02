#!/usr/bin/env bash
# Checks that a release build behaves as a shipped app, as far as a run without a display can
# show (docs/releasing.md, "Release mode"): --version answers first and writes nothing, the
# debug-only variables and the headless tooling do nothing, the streamer tools and the source
# tree aren't in the binary, and a start that can't open a window writes only the app's folders
# and sends nothing. Every run gets an empty HOME and XDG folders, and no display or session bus.
#
# Usage: scripts/appimage/release-mode.sh <AppImage or ghost-tv binary> [version] [channel]
#   version: expected in --version (any when empty); channel: the build's GHOST_TV_CHANNEL, empty
#   for a shipped build.
set -euo pipefail

target=$(realpath "${1:?usage: release-mode.sh <AppImage or binary> [version] [channel]}")
expected=${2:-}
channel=${3:-}
fail() { echo "::error::release-mode: $*" >&2; exit 1; }
step() { echo "== $*"; }

work=$(mktemp -d)
listener=
cleanup() { [ -z "$listener" ] || kill "$listener" 2>/dev/null || true; rm -rf "$work"; }
trap cleanup EXIT

case "$target" in
  *.AppImage)
    (cd "$work" && "$target" --appimage-extract >/dev/null)
    run=$work/squashfs-root/AppRun bin=$work/squashfs-root/usr/bin/ghost-tv
    ;;
  *) run=$target bin=$target ;;
esac

# A loopback HTTP server that logs every request: the update feed and the Sentry DSNs below point
# at it, so anything sent shows up in its log.
command -v python3 >/dev/null || fail "python3 is needed for the loopback listener"
python3 -c '
import http.server, sys
class Log(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): print(self.requestline, file=sys.stderr, flush=True)
    def do_GET(self): self.send_response(404); self.end_headers()
    do_POST = do_GET
server = http.server.HTTPServer(("127.0.0.1", 0), Log)
print(server.server_port, flush=True)
server.serve_forever()' >"$work/port" 2>"$work/requests" &
listener=$!
for _ in $(seq 50); do [ -s "$work/port" ] && break; sleep 0.1; done
port=$(cat "$work/port")
[ -n "$port" ] || fail "the loopback listener didn't start"

# Every variable a debug build or a development hook reads; a release build must ignore them.
DEV_VARS=(
  GHOST_TV_SMOKE=lofi GHOST_TV_SMOKE_SECS=1 GHOST_TV_SMOKE_ACCOUNTS=1 GHOST_TV_SMOKE_TWITCH_SIGN_IN=1
  GHOST_TV_KEYRING=memory GHOST_TV_UPDATE_FEED="http://127.0.0.1:$port/stable.json"
  GHOST_TV_SCENE_IMAGES="$work/images" GHOST_TV_SCENE_DEMO=live=30
  GHOST_TV_THEME=nord GHOST_TV_APPEARANCE=light GHOST_TV_ACCENT=red
  SENTRY_DSN_APP="http://public@127.0.0.1:$port/1" SENTRY_DSN_WORKER="http://public@127.0.0.1:$port/2"
)

# A fresh sandbox: $box holds HOME, the XDG folders and the working directory.
new_box() {
  box=$(mktemp -d "$work/box.XXXX")
  mkdir -p "$box/home" "$box/config" "$box/state" "$box/cache" "$box/data" "$box/run" "$box/cwd"
  chmod 700 "$box/run"
}

# Runs the app in $box for at most 30 seconds; its output goes to $box.out and $box.err.
in_box() {
  set +e
  (cd "$box/cwd" && env -i PATH="$PATH" LANG=C.UTF-8 HOME="$box/home" XDG_CONFIG_HOME="$box/config" \
    XDG_STATE_HOME="$box/state" XDG_CACHE_HOME="$box/cache" XDG_DATA_HOME="$box/data" XDG_RUNTIME_DIR="$box/run" \
    "${DEV_VARS[@]}" timeout 30 "$run" "$@" >"$box.out" 2>"$box.err")
  code=$?
  set -e
}

# What the run wrote, relative to $box (the empty folders it was given don't count).
written() { (cd "$box" && find . -mindepth 2 | sort); }

step "--version answers first: the version, no development channel, nothing written"
want="ghost-tv $expected"
[ -z "$channel" ] || want="$want ($channel)"
for args in "--version" "--version --snap $work/version.png --scene grid"; do
  new_box
  # shellcheck disable=SC2086 # the words are the arguments
  in_box $args
  out=$(cat "$box.out")
  [ "$code" = 0 ] || fail "ghost-tv $args exited $code: $(cat "$box.err")"
  if [ -n "$expected" ]; then
    [ "$out" = "$want" ] || fail "ghost-tv $args printed '$out', expected '$want'"
  else
    case "$out" in "ghost-tv "*) ;; *) fail "ghost-tv $args printed '$out'" ;; esac
    if [ -z "$channel" ]; then case "$out" in *"("*) fail "a shipped build printed a channel: '$out'" ;; esac; fi
  fi
  [ -z "$(written)" ] || fail "ghost-tv $args wrote files: $(written)"
  [ ! -e "$work/version.png" ] || fail "ghost-tv $args drew a snapshot"
done
echo "$out"

step "the binary: no streamer tools, no source-tree paths"
# Panic messages keep each crate's source path, so a compiled-in crate leaves its path behind.
for path in modules/stream-legacy/ sidecars/youtube-worker/dist; do
  if grep -a -q -F "$path" "$bin"; then fail "the binary contains '$path'"; fi
done
grep -a -q -F modules/youtube/src/ "$bin" || fail "the binary has no source paths at all, so the check above proves nothing"
echo ok

step "the headless tooling and scenes are left out (--snap, --list-scenes)"
for args in "--snap $work/grid.png --scene grid --settle" "--list-scenes"; do
  new_box
  # shellcheck disable=SC2086
  in_box $args
  [ "$code" != 0 ] || fail "ghost-tv $args succeeded: $(cat "$box.out")"
  # Rune opens its event loop before it refuses the flags, so without a display that fails first.
  grep -q -E 'no agent tooling|WAYLAND_DISPLAY nor' "$box.err" || fail "ghost-tv $args failed for another reason ($code): $(cat "$box.err")"
  if grep -q -w grid "$box.out"; then fail "ghost-tv $args listed scenes"; fi
  [ ! -e "$work/grid.png" ] || fail "ghost-tv $args drew a snapshot"
  [ -z "$(written)" ] || fail "ghost-tv $args wrote files: $(written)"
done
echo ok

step "a start without a display: no smoke run, nothing sent, only the app's folders written"
new_box
in_box
[ "$code" != 124 ] || fail "the app didn't exit without a display (30 s)"
sed 's/^/  stderr: /' "$box.err"
if grep -q '^smoke:' "$box.err"; then fail "a GHOST_TV_SMOKE run started"; fi
# Exiting may flush what was queued: give it a moment, then nothing may have arrived.
sleep 1
[ ! -s "$work/requests" ] || fail "requests were sent: $(cat "$work/requests")"
outside=$(written | grep -v -E '^\./(config|state|cache)/ghost-tv(/|$)' || true)
[ -z "$outside" ] || fail "files written outside the app's config, state and cache folders: $outside"
echo "exit $code; wrote: $(written | tr '\n' ' ')"

echo "release-mode: all checks passed"
