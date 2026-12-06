#!/usr/bin/env bash
# The release workflow's artifact pins: a build job publishes the SHA-256 of every file it uploads as
# a job output, and every later job checks the artifact it downloaded against that output before it
# runs anything from it or signs it, so a file replaced in between is caught.
#
# Usage:
#   scripts/release/sums.sh write <file>...   "<sha256>  <name>" per file (names without folders)
#   scripts/release/sums.sh check <dir>       the folder holds exactly the files in $EXPECTED (the
#                                             build job's output), with those digests
set -euo pipefail

case "${1:-}" in
  write)
    shift
    for f in "$@"; do
      printf '%s  %s\n' "$(sha256sum -- "$f" | cut -d' ' -f1)" "$(basename -- "$f")"
    done
    ;;
  check)
    dir=${2:?usage: sums.sh check <dir> (with EXPECTED set)}
    expected=${EXPECTED:?EXPECTED (the build job's sums output) is empty: the job that made the artifact didn't publish its digests}
    want=$(printf '%s\n' "$expected" | sed '/^$/d' | awk '{ print $2 }' | sort)
    have=$(cd "$dir" && find . -maxdepth 1 -type f -printf '%f\n' | sort)
    if [ "$want" != "$have" ]; then
      echo "::error::$dir doesn't hold exactly the files its build job made. Expected:" >&2
      printf '%s\n' "$want" >&2
      echo "Found:" >&2
      printf '%s\n' "$have" >&2
      exit 1
    fi
    if ! (cd "$dir" && printf '%s\n' "$expected" | sed '/^$/d' | sha256sum --check --strict -); then
      echo "::error::a file in $dir isn't the one its build job made (digest differs). Nothing was run or published from it." >&2
      exit 1
    fi
    ;;
  *)
    echo "usage: scripts/release/sums.sh write <file>... | check <dir>" >&2
    exit 2
    ;;
esac
