#!/usr/bin/env bash
# The release workflow's artifact pins: a build job publishes the SHA-256 of every file it uploads as
# a job output, and every later job checks the artifact it downloaded against that output before it
# runs anything from it or signs it, so a file replaced or added in between is caught.
#
# Usage:
#   scripts/release/sums.sh write <file>...   "<sha256>  <name>" per file (names without folders;
#                                             a name with white space is refused)
#   scripts/release/sums.sh check <dir>       the folder holds exactly the files in $EXPECTED (the
#                                             build job's output), with those digests, and nothing
#                                             else at any depth: no other file, folder or link
set -euo pipefail

case "${1:-}" in
  write)
    shift
    for f in "$@"; do
      name=$(basename -- "$f")
      if [[ "$name" =~ [[:space:]] ]]; then
        echo "sums.sh: the name \"$name\" has white space in it; artifact files must not" >&2
        exit 1
      fi
      printf '%s  %s\n' "$(sha256sum -- "$f" | cut -d' ' -f1)" "$name"
    done
    ;;
  check)
    dir=${2:?usage: sums.sh check <dir> with EXPECTED set}
    expected=${EXPECTED:?EXPECTED is empty: the build job that made the artifact published no digests}
    want=$(printf '%s\n' "$expected" | sed '/^$/d' | awk '{ print $2 }' | sort)
    # Everything under the folder, hidden or not, at any depth and of any type.
    have=$(cd "$dir" && find . -mindepth 1 -printf '%P\n' | sort)
    if [ "$want" != "$have" ]; then
      echo "::error::$dir does not hold exactly the files its build job made. Expected:" >&2
      printf '%s\n' "$want" >&2
      echo "Found:" >&2
      printf '%s\n' "$have" >&2
      exit 1
    fi
    if ! (cd "$dir" && printf '%s\n' "$expected" | sed '/^$/d' | sha256sum --check --strict -); then
      echo "::error::a file in $dir is not the one its build job made (its digest differs). Nothing was run or published from it." >&2
      exit 1
    fi
    ;;
  *)
    echo "usage: scripts/release/sums.sh write <file>... | check <dir>" >&2
    exit 2
    ;;
esac
