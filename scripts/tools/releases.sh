#!/usr/bin/env bash
# What the publish steps need to know about the `tools-*` releases, read-only: every `tools-*` tag
# there is, from releases and from tags, into <out>/existing.txt (a new sequence must be past all
# of them: a deleted immutable release's tag can't be used again); and <out>/reusable.json,
# `{ "<sha256>": "<url>" }` for each of the verified previous list's repacks that GitHub reports in
# a published release, fully uploaded, with that SHA-256, which a new list may point at instead of
# uploading it again. Drafts aren't visible to this job's token; publish.sh handles them.
#
# Usage: GH_REPO=<owner/name> scripts/tools/releases.sh <previous dir> <out>
# Needs gh (GH_TOKEN set) and jq.
set -euo pipefail

previous=${1:?usage: releases.sh <previous dir> <out>}
out=${2:?usage: releases.sh <previous dir> <out>}
mkdir -p "$out"
fail() { echo "releases: $*" >&2; exit 1; }
err=$(mktemp)
trap 'rm -f "$err"' EXIT

releases=$(gh api --paginate "repos/$GH_REPO/releases?per_page=100" 2>"$err") || fail "couldn't list the releases: $(cat "$err")"
refs=$(gh api --paginate "repos/$GH_REPO/git/matching-refs/tags/tools-" 2>"$err") || fail "couldn't list the tags: $(cat "$err")"
{
  jq -r '.[].tag_name' <<< "$releases"
  jq -r '.[].ref | ltrimstr("refs/tags/")' <<< "$refs"
} | grep -E '^tools-[1-9][0-9]{0,11}$' | sort -u > "$out/existing.txt" || true
echo "releases: $(wc -l < "$out/existing.txt") tools-* tags: $(xargs < "$out/existing.txt")"

echo '{}' > "$out/reusable.json"
[ "$(cat "$previous/state" 2>/dev/null)" = verified ] || { echo "releases: no verified previous list, so nothing is reused"; exit 0; }
prefix="https://github.com/$GH_REPO/releases/download/"
while IFS=$'\t' read -r url sha; do
  rest=${url#"$prefix"}
  tag=${rest%%/*} name=${rest#*/}
  if [ "$rest" = "$url" ] || ! [[ "$tag" =~ ^tools-[1-9][0-9]{0,11}$ ]] || [[ "$name" == */* ]]; then
    echo "releases: $url isn't one of ours; not reused"
    continue
  fi
  if ! release=$(gh api "repos/$GH_REPO/releases/tags/$tag" 2>"$err"); then
    grep -q "HTTP 404" "$err" || fail "couldn't read $tag: $(cat "$err")"
    echo "releases: $tag isn't published any more; $name is uploaded again"
    continue
  fi
  found=$(jq -r --arg name "$name" '[.assets[] | select(.name == $name) | "\(.digest // "") \(.state)"] | first // ""' <<< "$release")
  if [ "$found" = "sha256:$sha uploaded" ] && [ "$(jq -r .draft <<< "$release")" = false ]; then
    jq --arg sha "$sha" --arg url "$url" '.[$sha] = $url' "$out/reusable.json" > "$out/reusable.json.new"
    mv "$out/reusable.json.new" "$out/reusable.json"
    echo "releases: $name stays in $tag (GitHub reports sha256:$sha)"
  else
    echo "releases: $tag's $name isn't sha256:$sha (${found:-missing}); uploaded again"
  fi
done < <(jq -r '.tools.streamlink.targets[] | [.url, .sha256] | @tsv' "$previous/tools.json")