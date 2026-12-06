#!/usr/bin/env bash
# Reads the pointer (the file `latest` on the tools-list branch, through the API rather than the
# raw host's cache), fetches the list it names and its signature from the release
# tools-<sequence> into <dir>, verifies them with the tools list's public keys (PUBKEY,
# PUBKEY_SPARE) and requires the list to carry the pointer's sequence. Writes <dir>/state:
# `none` (no pointer yet: nothing published), `verified`, or `unverified`; and <dir>/pointer, the
# sequence it names (0 for none).
#
# A pointer that isn't a sequence, a release or list that isn't there, a signature that doesn't
# verify, a list of another sequence, or no public key to check it stops a publishing run
# (PUBLISHING=true); a dry run warns and goes on as if there were no list. A list without a
# signature stops any run, as does any other failure to fetch: an outage isn't "no list".
#
# Usage: PUBKEY=… PUBKEY_SPARE=… PUBLISHING=true|false GH_REPO=<owner/name> \
#          scripts/tools/previous.sh <dir>
# Needs gh (GH_TOKEN set), jq and minisign.
set -euo pipefail

dir=${1:?usage: previous.sh <dir>}
mkdir -p "$dir"
rm -f "$dir/tools.json" "$dir/tools.json.minisig" "$dir/state" "$dir/latest"
echo 0 > "$dir/pointer"
fail() { echo "previous: $*" >&2; exit 1; }
state() { echo "$1" > "$dir/state"; echo "previous: $1${2:+ ($2)}"; }
unverified() {
  rm -f "$dir/tools.json" "$dir/tools.json.minisig"
  if [ "${PUBLISHING:-false}" = true ]; then fail "$1; nothing is published"; fi
  echo "::warning::$1; this dry run treats it as if no list were published."
  state unverified "$1"
  exit 0
}

# Fails closed: only GitHub's 404 means there's no pointer yet.
if ! pointer=$(gh api "repos/$GH_REPO/contents/latest?ref=tools-list" 2>"$dir/err"); then
  if grep -q "HTTP 404" "$dir/err"; then state none "no pointer: nothing published yet"; exit 0; fi
  fail "couldn't read the pointer: $(cat "$dir/err")"
fi
# The app's rule (pointer.rs): at most 32 bytes, digits and at most one final newline, no leading
# zero, 1 to 10^11. Judged on the bytes themselves: no newline or NUL byte is dropped first.
jq -r '.content // ""' <<< "$pointer" | base64 -d > "$dir/latest" 2>/dev/null || true
bytes=$(wc -c < "$dir/latest")
digits=$(tr -d '\n' < "$dir/latest" | head -c 32)
newlines=$(tr -cd '\n' < "$dir/latest" | wc -c)
last=$(tail -c 1 "$dir/latest" | od -An -tx1 | tr -d ' \n')
if [ "$bytes" -gt 32 ] || [ "$newlines" -gt 1 ] || { [ "$newlines" = 1 ] && [ "$last" != 0a ]; } \
  || [ "$bytes" -ne $(( ${#digits} + newlines )) ] \
  || ! [[ "$digits" =~ ^[1-9][0-9]{0,11}$ ]] || [ "$digits" -gt 100000000000 ]; then
  unverified "the pointer isn't a sequence number (it holds $(head -c 40 "$dir/latest" | jq -Rs .))"
fi
sequence=$digits
echo "$sequence" > "$dir/pointer"
tag=tools-$sequence

if ! release=$(gh api "repos/$GH_REPO/releases/tags/$tag" 2>"$dir/err"); then
  grep -q "HTTP 404" "$dir/err" || fail "couldn't read the release $tag: $(cat "$dir/err")"
  unverified "the pointer names $tag, which isn't a published release"
fi
if ! jq -e '.assets[] | select(.name == "tools.json")' <<< "$release" >/dev/null; then
  unverified "the release $tag has no tools.json"
fi
gh release download "$tag" --repo "$GH_REPO" --dir "$dir" --pattern tools.json --pattern tools.json.minisig \
  || fail "couldn't download the tools.json of $tag and its signature"
[ -f "$dir/tools.json.minisig" ] || fail "the published tools.json in $tag has no signature"

[ -n "${PUBKEY:-}" ] || unverified "GHOST_TV_TOOLS_PUBKEY isn't set, so the published list can't be verified"
for key in "$PUBKEY" "${PUBKEY_SPARE:-}"; do
  if [ -n "$key" ] && minisign -V -q -P "$key" -m "$dir/tools.json" -x "$dir/tools.json.minisig"; then
    listed=$(jq -r .sequence "$dir/tools.json")
    [ "$listed" = "$sequence" ] || unverified "the list in $tag says it is sequence $listed"
    state verified "$tag, sequence $sequence"
    exit 0
  fi
done
unverified "the published tools.json in $tag isn't signed with the tools list key"