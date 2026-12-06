#!/usr/bin/env bash
# Publishes a checked and signed list from <dir> (tools.json, tools.json.minisig, the repacks)
# to the `tools` prerelease. Each file is uploaded unless an asset of its name is there with its
# SHA-256 and fully uploaded; one with another digest, or half uploaded, is deleted and uploaded
# again, and every upload's digest is read back. Repacks go first, the signature and the list
# last. With a verified previous list (PREVIOUS=verified), repacks not in KEEP (the names the new
# and the previous list use, from verify's outputs) are deleted; otherwise nothing is.
#
# Usage: GH_REPO=<owner/name> PREVIOUS=verified|unverified|none KEEP="<names>" \
#          scripts/tools/publish.sh <dir>
# Needs gh (GH_TOKEN set) and jq.
set -euo pipefail

dir=${1:?usage: publish.sh <dir>}
fail() { echo "::error::$*"; exit 1; }
sha() { sha256sum "$1" | cut -d' ' -f1; }
err=$(mktemp)
trap 'rm -f "$err"' EXIT

release() {
  gh api "repos/$GH_REPO/releases/tags/tools" 2>"$err"
}

if ! release >/dev/null; then
  grep -q "HTTP 404" "$err" || fail "couldn't read the tools release: $(cat "$err")"
  # A prerelease, never "latest": the app updater reads releases/latest.
  gh release create tools --repo "$GH_REPO" --prerelease --latest=false --target master --title "Tools list" \
    --notes "yt-dlp and Streamlink versions for installed ghost-tv apps, updated by the Tools workflow. Not an app release."
fi

asset() {
  jq -r --arg name "$2" --arg field "$3" '[.assets[] | select(.name == $name) | .[$field] // ""] | first // ""' <<< "$1"
}

put() {
  local file=$1 name want json digest state
  name=$(basename "$file")
  want="sha256:$(sha "$file")"
  json=$(release) || fail "couldn't read the tools release: $(cat "$err")"
  digest=$(asset "$json" "$name" digest)
  state=$(asset "$json" "$name" state)
  if [ "$digest" = "$want" ] && [ "$state" = uploaded ]; then
    echo "publish: $name is there already"
    return
  fi
  if [ -n "$digest$state" ]; then
    echo "publish: $name is there with ${digest:-no digest} ($state): replacing it"
    gh release delete-asset tools "$name" --repo "$GH_REPO" --yes
  fi
  gh release upload tools "$file" --repo "$GH_REPO"
  json=$(release) || fail "couldn't read the tools release: $(cat "$err")"
  digest=$(asset "$json" "$name" digest)
  state=$(asset "$json" "$name" state)
  [ "$digest" = "$want" ] && [ "$state" = uploaded ] || fail "$name was uploaded, but GitHub has ${digest:-no digest} ($state), not $want"
  echo "publish: $name uploaded, $want"
}

for zip in "$dir"/streamlink-*.zip; do
  [ -e "$zip" ] && put "$zip"
done
put "$dir/tools.json.minisig"
put "$dir/tools.json"

if [ "${PREVIOUS:-}" = verified ]; then
  json=$(release) || fail "couldn't read the tools release: $(cat "$err")"
  for name in $(jq -r '.assets[].name | select(startswith("streamlink-") and endswith(".zip"))' <<< "$json"); do
    case " ${KEEP:-} " in
      *" $name "*) ;;
      *) echo "publish: removing $name, which no list names"; gh release delete-asset tools "$name" --repo "$GH_REPO" --yes ;;
    esac
  done
else
  echo "publish: no verified previous list, so no old repack is removed"
fi