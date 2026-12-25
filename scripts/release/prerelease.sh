#!/usr/bin/env bash
# Publishes <file>... as the release $TAG, in an order that never leaves a published release half
# made: a DRAFT is created (or the one a failed run left is reused), every file is uploaded unless
# an asset of its name is there with its SHA-256 and fully uploaded (another digest, or half
# uploaded, is deleted and uploaded again; an asset no file here names is deleted), every digest is
# read back, and only then is it published: a prerelease, never "latest". Then it checks that:
# published, a prerelease, every digest, the latest release neither this one nor another of its
# kind (dev-*, tools-*), and, when the repository setting is readable and on, immutable. A release
# already published by an earlier attempt of this run is only checked; nothing is changed in it.
#
# GitHub refuses to create or publish a release on a commit whose .github/workflows differ from the
# default branch's unless the token may change workflows, which GITHUB_TOKEN never may. So once a
# later merge has changed them, this exits with status 3: nothing is published and no draft is left.
# Any other failure is status 1 (2 for bad usage).
#
# Usage: GH_REPO=<owner/name> TAG=<kind>-<n> TITLE=<title> NOTES_FILE=<file> TARGET=<commit> \
#          [OTHER_FILES_HINT=<what to do about a release with other files>] \
#          scripts/release/prerelease.sh <file>...
# Needs gh (GH_TOKEN set, contents: write) and jq.
set -euo pipefail

[ $# -gt 0 ] || { echo "usage: prerelease.sh <file>..."; exit 2; }
tag=${TAG:?}
title=${TITLE:?}
notes=${NOTES_FILE:?}
kind=${tag%-*}-
# To stderr: callers capture or discard stdout.
fail() { echo "::error::publish: $*" >&2; exit 1; }
sha() { sha256sum "$1" | cut -d' ' -f1; }
err=$(mktemp)
trap 'rm -f "$err"' EXIT
api() { gh api "$@" 2>"$err" || fail "GitHub refused $*: $(cat "$err")"; }

[ -f "$notes" ] || fail "there are no release notes at $notes"
files=("$@")
digests=()
for file in "${files[@]}"; do
  [ -f "$file" ] || fail "there is no file $file; nothing was published"
  digests+=("sha256:$(sha "$file")")
done
want=$(for i in "${!files[@]}"; do echo "$(basename "${files[i]}") ${digests[i]} uploaded"; done | sort)

# The tree of .github/workflows at a commit, or on the default branch when none is given; nothing
# when there is no such folder.
workflows() {
  local listing
  if listing=$(gh api "repos/$GH_REPO/contents/.github${1:+?ref=$1}" 2>"$err"); then
    jq -r '[.[] | select(.name == "workflows" and .type == "dir") | .sha] | first // ""' <<< "$listing"
  # GitHub answers 404 for a commit it doesn't have too, which says nothing about the folder.
  elif ! grep -q "HTTP 404" "$err" || grep -q "No commit found" "$err"; then
    fail "couldn't read .github/workflows at ${1:-the default branch}: $(cat "$err"). Run this job again"
  fi
}
# Ends the run with status 3, deleting this run's draft, if GitHub would now refuse the commit.
stop_if_overtaken() {
  local ours theirs
  ours=$(workflows "${TARGET:?}") || exit 1
  theirs=$(workflows "") || exit 1
  [ "$ours" != "$theirs" ] || return 0
  if [ -n "$id" ]; then api -X DELETE "repos/$GH_REPO/releases/$id" >/dev/null; fi
  echo "publish: .github/workflows on the default branch differ from those of $TARGET, so GitHub refuses this token a release on it; $tag isn't published and no draft of it is left"
  exit 3
}
# A call that creates or publishes the release. A merge can land between the check and the call, so
# a refusal that may be about the workflows is checked again.
release_call() {
  if gh api "$@" >/dev/null 2>"$err"; then return 0; fi
  local refusal
  refusal=$(cat "$err")
  if grep -qE "HTTP (403|404)" <<< "$refusal"; then stop_if_overtaken; fi
  fail "GitHub refused $*: $refusal"
}

# Drafts have no tag yet, so they're found by listing (this token sees them).
find_release() {
  local listed
  listed=$(api --paginate "repos/$GH_REPO/releases?per_page=100") || exit 1
  jq -s --arg tag "$tag" '[add[] | select(.tag_name == $tag)]' <<< "$listed"
}
have() { jq -r '.assets[] | "\(.name) \(.digest // "none") \(.state)"' <<< "$1" | sort; }
expected() { echo "$want"; }

id=
found=$(find_release)
count=$(jq length <<< "$found")
case $count in
  0)
    stop_if_overtaken
    echo "publish: creating the draft $tag"
    release_call -X POST "repos/$GH_REPO/releases" -f tag_name="$tag" -f target_commitish="${TARGET:?}" -f name="$title" \
      -F body="@$notes" -F draft=true -F prerelease=true -f make_latest=false
    found=$(find_release)
    ;;
  1) ;;
  *) fail "there are $count releases for $tag; delete the drafts among them and run this job again" ;;
esac
id=$(jq -r '.[0].id' <<< "$found")
release=$(jq '.[0]' <<< "$found")

if [ "$(jq -r .draft <<< "$release")" = false ]; then
  [ "$(have "$release")" = "$(expected)" ] || fail "$tag is already published with other files than this run's; nothing was changed.${OTHER_FILES_HINT:+ $OTHER_FILES_HINT}"
  echo "publish: $tag is already published with exactly these files (an earlier attempt of this run)"
else
  for i in "${!files[@]}"; do
    file=${files[i]} digest=${digests[i]}
    name=$(basename "$file")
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
  stop_if_overtaken
  # The title, notes and commit again: a reused draft has the failed attempt's.
  release_call -X PATCH "repos/$GH_REPO/releases/$id" -F draft=false -F prerelease=true -f make_latest=false \
    -f target_commitish="${TARGET:?}" -f name="$title" -F body="@$notes"
fi

release=$(api "repos/$GH_REPO/releases/tags/$tag")
[ "$(jq -r .draft <<< "$release")" = false ] || fail "$tag isn't published"
[ "$(jq -r .prerelease <<< "$release")" = true ] || fail "$tag isn't a prerelease; mark it one (Releases › $tag › Edit) before the pointer moves"
[ "$(have "$release")" = "$(expected)" ] || fail "$tag's published files aren't this run's"
if latest=$(gh api "repos/$GH_REPO/releases/latest" 2>"$err"); then
  name=$(jq -r .tag_name <<< "$latest")
  if [ "$name" = "$tag" ] || [[ "$name" == "$kind"* ]]; then
    fail "$name is marked as the latest release, which the app feed reads; mark the newest app release latest again"
  fi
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
