#!/usr/bin/env bash
# Checks the `tools` artifact in <dir> against the verify job's outputs, which a later job can't
# change (an artifact could be replaced): tools.json's SHA-256 (LIST_SHA256), every repack's
# (ASSETS, `name=sha256` separated by spaces), that the list names exactly the files verify
# checked (TARGETS, every target's SHA-256, sorted), that its repacks in the new release
# tools-<SEQUENCE> are exactly the artifact's and any other is in a release it keeps (KEEP), and
# that nothing else is in the artifact. Used by the artifact job on every run and by publish
# before it signs.
#
# Usage: LIST_SHA256=… TARGETS=… ASSETS=… SEQUENCE=… KEEP=… GH_REPO=<owner/name> \
#          scripts/tools/check-artifact.sh <dir>
set -euo pipefail

dir=${1:?usage: check-artifact.sh <dir>}
fail() { echo "::error::$*. Nothing was published."; exit 1; }
sha() { sha256sum "$1" | cut -d' ' -f1; }

[ -f "$dir/tools.json" ] || fail "the artifact has no tools.json"
[ "$(sha "$dir/tools.json")" = "${LIST_SHA256:?}" ] || fail "tools.json isn't the list verify wrote"
expected=" tools.json"
for pair in ${ASSETS?}; do
  name=${pair%%=*} want=${pair#*=}
  [ -f "$dir/$name" ] || fail "$name is missing"
  [ "$(sha "$dir/$name")" = "$want" ] || fail "$name isn't the file verify wrote"
  expected="$expected $name"
done
for file in "$dir"/* "$dir"/.[!.]*; do
  [ -e "$file" ] || continue
  case " $expected " in *" $(basename "$file") "*) ;; *) fail "$(basename "$file") isn't a file verify made" ;; esac
done
named=$(jq -r '[.tools[].targets[].sha256] | sort | join(" ")' "$dir/tools.json")
[ "$named" = "${TARGETS:?}" ] || fail "the list names other files than verify checked"
[ "$(jq .sequence "$dir/tools.json")" = "${SEQUENCE:?}" ] || fail "the list isn't sequence $SEQUENCE"
releases="https://github.com/${GH_REPO:?}/releases/download/"
new=$(jq -r --arg p "${releases}tools-$SEQUENCE/" '[.tools.streamlink.targets[].url | select(startswith($p)) | ltrimstr($p)] | sort | join(" ")' "$dir/tools.json")
[ "$new" = "$(for pair in $ASSETS; do echo "${pair%%=*}"; done | sort | xargs)" ] || fail "the list's repacks in tools-$SEQUENCE aren't the ones in the artifact"
for url in $(jq -r --arg p "${releases}tools-$SEQUENCE/" '.tools.streamlink.targets[].url | select(startswith($p) | not)' "$dir/tools.json"); do
  rest=${url#"$releases"}
  [ "$rest" != "$url" ] || fail "$url isn't in one of our releases"
  case " ${KEEP:?} " in *" ${rest%%/*} "*) echo "Reused: $url" ;; *) fail "$url is in a release that isn't kept" ;; esac
done
echo "Every file matches verify's SHA-256s: tools.json $LIST_SHA256; ${ASSETS:-no new repack}"