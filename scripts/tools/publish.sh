#!/usr/bin/env bash
# Publishes a checked and signed list from <dir> (tools.json, tools.json.minisig, the repacks this
# list introduces) as the release tools-<SEQUENCE>, in an order that never leaves a published
# release half made: a DRAFT is created (or the one a failed run left is reused), every file is
# uploaded unless an asset of its name is there with its SHA-256 and fully uploaded (another
# digest, or half uploaded, is deleted and uploaded again; an asset no file here names is
# deleted), every digest is read back, and only then is it published: a prerelease, never
# "latest". Then it checks that: published, a prerelease, every digest, the latest release not a
# tools one, and, when the repository setting is readable and on, immutable. A release already
# published by an earlier attempt of this run is only checked; nothing is changed in it.
#
# Usage: GH_REPO=<owner/name> SEQUENCE=<n> TARGET=<commit> scripts/tools/publish.sh <dir>
# Needs gh (GH_TOKEN set, contents: write) and jq.
set -euo pipefail

dir=${1:?usage: publish.sh <dir>}
tag="tools-${SEQUENCE:?}"
fail() { echo "::error::publish: $*"; exit 1; }
sha() { sha256sum "$1" | cut -d' ' -f1; }
err=$(mktemp)
trap 'rm -f "$err"' EXIT
api() { gh api "$@" 2>"$err" || fail "GitHub refused $*: $(cat "$err")"; }

files=("$dir"/streamlink-*.zip "$dir/tools.json.minisig" "$dir/tools.json")
want=$(for f in "${files[@]}"; do [ -e "$f" ] && echo "$(basename "$f") sha256:$(sha "$f") uploaded"; done | sort)

# Drafts have no tag yet, so they're found by listing (this token sees them).
find_release() {
  api --paginate "repos/$GH_REPO/releases?per_page=100" | jq -s --arg tag "$tag" '[add[] | select(.tag_name == $tag)]'
}
have() { jq -r '.assets[] | "\(.name) \(.digest // "none") \(.state)"' <<< "$1" | sort; }
expected() { echo "$want"; }

found=$(find_release)
case $(jq length <<< "$found") in
  0)
    echo "publish: creating the draft $tag"
    api -X POST "repos/$GH_REPO/releases" -f tag_name="$tag" -f target_commitish="${TARGET:?}" -f name="Tools list $SEQUENCE" \
      -f body="yt-dlp and Streamlink versions for installed ghost-tv apps (sequence $SEQUENCE), published by the Tools workflow. Not an app release." \
      -F draft=true -F prerelease=true -f make_latest=false >/dev/null
    found=$(find_release)
    ;;
  1) ;;
  *) fail "there are $(jq length <<< "$found") releases for $tag; delete the drafts among them and run this job again" ;;
esac
id=$(jq -r '.[0].id' <<< "$found")
release=$(jq '.[0]' <<< "$found")

if [ "$(jq -r .draft <<< "$release")" = false ]; then
  [ "$(have "$release")" = "$(expected)" ] || fail "$tag is already published with other files than this run's; nothing was changed. A later run publishes a new sequence and the old one is deleted with old releases"
  echo "publish: $tag is already published with exactly these files (an earlier attempt of this run)"
else
  for file in "${files[@]}"; do
    [ -e "$file" ] || continue
    name=$(basename "$file") digest="sha256:$(sha "$file")"
    asset=$(jq -c --arg name "$name" '[.assets[] | select(.name == $name)] | first // empty' <<< "$release")
    if [ -n "$asset" ]; then
      if [ "$(jq -r '"\(.digest) \(.state)"' <<< "$asset")" = "$digest uploaded" ]; then
        echo "publish: $name is in the draft already"
        continue
      fi
      echo "publish: the draft's $name is $(jq -r '"\(.digest // "without a digest") (\(.state))"' <<< "$asset"): replacing it"
      api -X DELETE "repos/$GH_REPO/releases/assets/$(jq -r .id <<< "$asset")" >/dev/null
    fi
    api -X POST -H "Content-Type: application/octet-stream" "https://uploads.github.com/repos/$GH_REPO/releases/$id/assets?name=$name" --input "$file" >/dev/null
    echo "publish: uploaded $name"
  done
  release=$(api "repos/$GH_REPO/releases/$id")
  for extra in $(jq -r '.assets[] | "\(.id)/\(.name)"' <<< "$release"); do
    grep -q "^${extra#*/} " <<< "$want" && continue
    echo "publish: deleting ${extra#*/} from the draft: no file of this run"
    api -X DELETE "repos/$GH_REPO/releases/assets/${extra%%/*}" >/dev/null
  done
  release=$(api "repos/$GH_REPO/releases/$id")
  if [ "$(have "$release")" != "$(expected)" ]; then
    echo "GitHub has:"; have "$release"; echo "This run uploaded:"; expected
    fail "the draft $tag's digests aren't the files uploaded; it stays a draft, nothing was published. Run this job again"
  fi
  echo "publish: every digest read back matches; publishing $tag"
  api -X PATCH "repos/$GH_REPO/releases/$id" -F draft=false -F prerelease=true -f make_latest=false >/dev/null
fi

release=$(api "repos/$GH_REPO/releases/tags/$tag")
[ "$(jq -r .draft <<< "$release")" = false ] || fail "$tag isn't published"
[ "$(jq -r .prerelease <<< "$release")" = true ] || fail "$tag isn't a prerelease; mark it one (Releases › $tag › Edit) before the pointer moves"
[ "$(have "$release")" = "$(expected)" ] || fail "$tag's published files aren't this run's"
if latest=$(gh api "repos/$GH_REPO/releases/latest" 2>"$err"); then
  case $(jq -r .tag_name <<< "$latest") in
    tools-*) fail "$(jq -r .tag_name <<< "$latest") is marked as the latest release, which the app feed reads; mark the newest app release latest again" ;;
  esac
else
  grep -q "HTTP 404" "$err" || fail "couldn't read the latest release: $(cat "$err")"
fi
immutable=$(jq -r '.immutable // false' <<< "$release")
if setting=$(gh api "repos/$GH_REPO/immutable-releases" 2>"$err"); then
  enabled=$(jq -r .enabled <<< "$setting")
  echo "publish: immutable releases are $([ "$enabled" = true ] && echo on || echo off) for the repository; $tag is $([ "$immutable" = true ] && echo immutable || echo mutable)"
  [ "$enabled" != true ] || [ "$immutable" = true ] || fail "immutable releases are on, but $tag isn't immutable"
else
  echo "publish: the immutable releases setting isn't readable with this token ($(head -c 120 "$err")); $tag is $([ "$immutable" = true ] && echo immutable || echo mutable)"
fi
echo "publish: $tag is published, a prerelease, not latest, with every file's digest checked"