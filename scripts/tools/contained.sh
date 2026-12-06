#!/usr/bin/env bash
# Runs a command in a throwaway container for the smoke test, which runs the downloaded yt-dlp
# and Streamlink: as an unprivileged user (nobody) with no capabilities and no way to gain any, a
# read-only root filesystem and a private /tmp, in its own process namespace (no runner process,
# so no runtime token, is visible), with no Docker socket and none of the runner's variables.
# Mounted: <inputs> read-only at /in, the smoke scripts and their packages read-only at /smoke,
# and <outputs> at /out, the only place it can write that outlives it. The network stays on: the
# smoke test needs YouTube and Twitch; with SMOKE_NETWORK it is that bridge network, which
# smoke-network.sh keeps from the cloud's metadata addresses and the runner itself.
#
# CONTAINER_NAME names it, so a later step can stop it whatever happened; --init gives it an init
# process that passes signals on and reaps, so a stop doesn't wait on a program that ignores one.
#
# The image is Node's official Debian slim image for the Node the workflows use (the smoke script
# is TypeScript), pinned by digest: Debian's glibc (2.36) runs yt-dlp's onedir build and
# Streamlink's manylinux_2_28 tree, which brings its own Python, and it has the bash Streamlink's
# AppRun needs.
#
# Usage: [CONTAINER_NAME=…] [SMOKE_NETWORK=…] scripts/tools/contained.sh <inputs> <outputs> -- <command...>
set -euo pipefail

image=node:24-bookworm-slim@sha256:f3690d9da7fcdea20facb2f14f08cbd0f6e442164d8b4bae44f11e850597b48f
inputs=$(realpath "${1:?usage: contained.sh <inputs> <outputs> -- <command...>}")
outputs=$(realpath "${2:?usage: contained.sh <inputs> <outputs> -- <command...>}")
shift 2
[ "${1:-}" = -- ] && shift
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)

args=(run --rm --init)
if [ -n "${CONTAINER_NAME:-}" ]; then args+=(--name "$CONTAINER_NAME"); fi
if [ -n "${SMOKE_NETWORK:-}" ]; then args+=(--network "$SMOKE_NETWORK"); fi
args+=(
  --user 65534:65534 --cap-drop ALL --security-opt no-new-privileges
  --read-only --tmpfs "/tmp:rw,nosuid,nodev,size=1g"
  --pids-limit 1024 --memory 4g
  --env HOME=/tmp --env LANG=C.UTF-8 --env PYTHONDONTWRITEBYTECODE=1
  --mount "type=bind,src=$inputs,dst=/in,readonly"
  --mount "type=bind,src=$repo/scripts/tools,dst=/smoke/scripts/tools,readonly"
  --mount "type=bind,src=$(realpath "$repo/node_modules"),dst=/smoke/node_modules,readonly"
  --mount "type=bind,src=$repo/package.json,dst=/smoke/package.json,readonly"
  --mount "type=bind,src=$outputs,dst=/out"
  --workdir /tmp
  "$image" "$@")
printf 'contained: docker'
printf ' %q' "${args[@]}"
printf '\n'
exec docker "${args[@]}"