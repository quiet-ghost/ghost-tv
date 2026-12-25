#!/usr/bin/env bash
# Publishes dev build $NUMBER from <dir>, which holds this build's files (the AppImage, the Windows
# zip and setup, both THIRD_PARTY_NOTICES, *-sources.tar, yt-dlp-*.tar.gz), already checked
# against its build's digests: the signed feed dev.json and SHA256SUMS are added, the release
# dev-$NUMBER is published once complete (scripts/release/prerelease.sh), then the dev-channel
# branch's pointer moves to it and old builds are deleted. A build the channel is already past
# publishes nothing, nor does one whose commit GitHub no longer takes a release on because a later
# merge changed the workflows. Run again after a failure, with the same files, it finishes the job.
#
# Usage: GH_REPO=<owner/name> NUMBER=<n> COMMIT=<sha> CHANGE=<line> BUILT_SUMS=<file of
#          "<sha256>  <name>" lines> PUBKEY=<dev public key> SIGNING_KEY_FILE=<file> \
#          [SIGNING_PASSWORD=…] [REMOTE=<git url>] scripts/dev-channel/publish.sh <dir>
# Needs gh (GH_TOKEN set, contents: write), git, jq, minisign and node.
set -euo pipefail

dir=${1:?usage: publish.sh <dir>}
# Kept out of the environment of every program but minisign, which reads it on stdin.
password=${SIGNING_PASSWORD:-}
unset SIGNING_PASSWORD
fail() { echo "::error::publish: $*" >&2; exit 1; }
[[ "${NUMBER:-}" =~ ^[1-9][0-9]{0,11}$ ]] && [ "$NUMBER" -le 100000000000 ] || fail "NUMBER '${NUMBER:-}' isn't a build number; nothing was published"
[[ "${COMMIT:-}" =~ ^[0-9a-f]{40}$ ]] || fail "COMMIT '${COMMIT:-}' isn't a full commit hash; nothing was published"
: "${GH_REPO:?}" "${PUBKEY:?}" "${SIGNING_KEY_FILE:?}" "${BUILT_SUMS:?}"
[ -f "$SIGNING_KEY_FILE" ] || fail "there is no signing key file; nothing was published"
[ -f "$BUILT_SUMS" ] || fail "there is no list of the build's digests at $BUILT_SUMS; nothing was published"

tag=dev-$NUMBER
version=0.0.0-dev-$NUMBER
here=$(cd "$(dirname "$0")" && pwd)
dir=$(cd "$dir" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
err=$work/err

if answer=$(gh api "repos/$GH_REPO/contents/latest?ref=dev-channel" 2>"$err"); then
  pointed=$(jq -r '.content // ""' <<< "$answer" | base64 -d | head -c 32 | tr -d '\n' || true)
  [[ "$pointed" =~ ^[1-9][0-9]{0,11}$ ]] || fail "the dev-channel branch's latest isn't a build number, so nothing was published. Put the newest published build's number in it"
  if [ "$pointed" -gt "$NUMBER" ]; then
    echo "publish: superseded: the dev channel is at dev-$pointed, past $tag; nothing was published"
    exit 0
  fi
else
  grep -q "HTTP 404" "$err" || fail "couldn't read the dev channel's pointer, so nothing was published: $(cat "$err"). Run this job again"
fi
refs=$(gh api "repos/$GH_REPO/git/matching-refs/tags/$tag" 2>"$err") || fail "couldn't look for the tag $tag, so nothing was published: $(cat "$err")"
jq -e 'type == "array"' <<< "$refs" > /dev/null 2>&1 || fail "GitHub's list of tags can't be read, so nothing was published. Run this job again"
if jq -e --arg ref "refs/tags/$tag" 'any(.[]; .ref == $ref)' <<< "$refs" > /dev/null; then
  tagged=$(gh api "repos/$GH_REPO/commits/tags/$tag" 2>"$err") || fail "couldn't read the commit of $tag, so nothing was published: $(cat "$err")"
  tagged=$(jq -r '.sha | strings' <<< "$tagged") && [ -n "$tagged" ] || fail "GitHub's answer for the tag $tag names no commit, so nothing was published. Run this job again"
  [ "$tagged" = "$COMMIT" ] || fail "the tag $tag is on $tagged, not on $COMMIT: one number means one commit. Nothing was published"
fi

# The only file in the folder matching a pattern.
one() {
  local found=("$dir"/$1)
  [ "${#found[@]}" = 1 ] && [ -f "${found[0]}" ] || fail "expected exactly one $1 in the build's files; nothing was published"
  echo "${found[0]}"
}
shopt -s nullglob
appimage=$(one 'ghost-tv-*-x86_64.AppImage')
zip=$(one 'ghost-tv-*-windows-x86_64.zip')
setup=$(one 'ghost-tv-*-windows-x86_64-setup.exe')
notices=("$dir/THIRD_PARTY_NOTICES.md" "$dir/THIRD_PARTY_NOTICES-windows.md")
sources=("$dir"/*-sources.tar)
ytdlp=("$dir"/yt-dlp-*.tar.gz)
shopt -u nullglob
[ -f "${notices[0]}" ] && [ -f "${notices[1]}" ] && [ "${#sources[@]}" -gt 0 ] && [ "${#ytdlp[@]}" -gt 0 ] ||
  fail "the build's files lack a THIRD_PARTY_NOTICES, a *-sources.tar or the yt-dlp source; nothing was published"

rm -f "$dir/dev.json" "$dir/dev.json.minisig" "$dir/SHA256SUMS"
node "$here/../release/feed.ts" --channel dev --repo "$GH_REPO" --tag "$tag" --version "$version" \
  --target linux-x86_64="$appimage" --target windows-x86_64="$zip" --download windows-x86_64="$setup" --out "$dir/dev.json"
# The feed must name exactly the files the builds made.
tr -d '\r' < "$BUILT_SUMS" > "$work/built"
named=$(jq -r '.targets[] | ., (.download // empty) | "\(.sha256)  \(.url | split("/") | last)"' "$dir/dev.json")
while read -r line; do
  grep -qxF -- "$line" "$work/built" || fail "the feed names '$line', which isn't a file the build made. Nothing was signed or published"
done <<< "$named"

comment="ghost-tv $version dev"
# A published build keeps its signature: published files never change, and minisign may sign the
# same bytes differently each time.
if release=$(gh api "repos/$GH_REPO/releases/tags/$tag" 2>"$err"); then
  jq -e '.assets | type == "array"' <<< "$release" > /dev/null || fail "GitHub's answer for the published $tag lists no files; nothing was changed. Run this job again"
  if jq -e 'any(.assets[]; .name == "dev.json.minisig")' <<< "$release" > /dev/null; then
    mkdir "$work/published"
    gh release download "$tag" --repo "$GH_REPO" --dir "$work/published" --pattern dev.json.minisig ||
      fail "couldn't download $tag's published signature; nothing was changed. Run this job again"
    if [ "$(sed -n 3p "$work/published/dev.json.minisig")" = "trusted comment: $comment" ] &&
      minisign -V -H -q -P "$PUBKEY" -m "$dir/dev.json" -x "$work/published/dev.json.minisig"; then
      cp "$work/published/dev.json.minisig" "$dir/dev.json.minisig"
    fi
  fi
else
  grep -q "HTTP 404" "$err" || fail "couldn't look for the release $tag, so nothing was published: $(cat "$err"). Run this job again"
fi
if [ ! -f "$dir/dev.json.minisig" ]; then
  # A here-string, not a pipeline: minisign leaves stdin unread for a key without a passphrase, and
  # under pipefail a writer that loses that race fails the signing. bash puts a short one in a pipe, not a file.
  minisign -S -s "$SIGNING_KEY_FILE" -m "$dir/dev.json" -t "$comment" > /dev/null <<< "$password" ||
    fail "the feed couldn't be signed (the key file or its password is wrong); nothing was published"
fi
# The key the builds carry must accept it, prehashed (-H) as the app requires.
minisign -V -H -q -P "$PUBKEY" -m "$dir/dev.json" ||
  fail "the feed's signature doesn't verify with GHOST_TV_DEV_PUBKEY, the key built into the app: the signing secret is another key pair's. Nothing was published (docs/dev-channel.md)"

files=("$appimage" "$setup" "$zip" "${notices[@]}" "${sources[@]}" "${ytdlp[@]}" "$dir/dev.json" "$dir/dev.json.minisig")
names=()
for file in "${files[@]}"; do names+=("$(basename "$file")"); done
(cd "$dir" && sha256sum -- "${names[@]}" > SHA256SUMS)

# The commit's title is anyone's text: in an indented code block nothing in it mentions, links or
# formats. The last line is how prune.sh knows the releases this made.
change=$(printf '%s' "${CHANGE:-}" | tr '\r\n' '  ')
cat > "$work/notes.md" <<NOTES
What changed:

    ${change:-${COMMIT:0:7}}

Commit: $COMMIT

This is a development build of ghost-tv, made from master. It updates itself: install it once and
later development builds arrive by themselves.

Download first:

- Linux: \`$(basename "$appimage")\`
- Windows: \`$(basename "$setup")\`

More: [the development channel](https://github.com/$GH_REPO/blob/master/docs/dev-channel.md).

<!-- ghost-tv-dev-channel -->
NOTES

status=0
TAG="$tag" TITLE="$version" NOTES_FILE="$work/notes.md" TARGET="$COMMIT" \
  OTHER_FILES_HINT="A published build never changes; the next merge publishes the next number" \
  "$here/../release/prerelease.sh" "${files[@]}" "$dir/SHA256SUMS" || status=$?
case $status in
  0) ;;
  3)
    echo "publish: superseded: a later merge changed the workflows, so GitHub won't let this token publish $COMMIT. Nothing was published; the later merge's build carries this change."
    exit 0
    ;;
  *) exit "$status" ;;
esac
# Only now: the release is complete and checked, so the pointer never names a missing file.
BRANCH=dev-channel RELEASE="$tag" MESSAGE="dev-channel: build $NUMBER" "$here/../release/pointer.sh" "$NUMBER"
"$here/prune.sh"
