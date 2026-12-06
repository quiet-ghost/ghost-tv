#!/usr/bin/env bash
# Fetches the published tools list and its signature into <dir> and verifies them with the tools
# list's public keys (PUBKEY, PUBKEY_SPARE). Writes <dir>/state: `none` (no list published yet:
# no `tools` release, or no tools.json on it), `verified`, or `unverified`. A list whose signature
# doesn't verify, or without the public key to check it, stops a publishing run (PUBLISHING=true);
# a dry run warns and goes on as if there were no list. A list without a signature stops any run,
# as does any other failure to fetch: an outage isn't "no list".
#
# Usage: PUBKEY=… PUBKEY_SPARE=… PUBLISHING=true|false GH_REPO=<owner/name> \
#          scripts/tools/previous.sh <dir>
# Needs gh (GH_TOKEN set) and minisign.
set -euo pipefail

dir=${1:?usage: previous.sh <dir>}
mkdir -p "$dir"
rm -f "$dir/tools.json" "$dir/tools.json.minisig"
fail() { echo "previous: $*" >&2; exit 1; }
state() { echo "$1" > "$dir/state"; echo "previous: $1${2:+ ($2)}"; }

# Fails closed: only GitHub's 404 means there's no release.
if ! release=$(gh api "repos/$GH_REPO/releases/tags/tools" 2>"$dir/err"); then
  if grep -q "HTTP 404" "$dir/err"; then state none "no tools release"; exit 0; fi
  fail "couldn't read the tools release: $(cat "$dir/err")"
fi
if ! jq -e '.assets[] | select(.name == "tools.json")' <<< "$release" >/dev/null; then
  state none "the tools release has no tools.json"
  exit 0
fi
gh release download tools --repo "$GH_REPO" --dir "$dir" --pattern tools.json --pattern tools.json.minisig \
  || fail "couldn't download the published tools.json and its signature"
[ -f "$dir/tools.json.minisig" ] || fail "the published tools.json has no signature"

unverified() {
  rm -f "$dir/tools.json" "$dir/tools.json.minisig"
  if [ "${PUBLISHING:-false}" = true ]; then fail "$1; nothing is published"; fi
  echo "::warning::$1; this dry run treats it as if no list were published."
  state unverified "$1"
  exit 0
}
[ -n "${PUBKEY:-}" ] || unverified "GHOST_TV_TOOLS_PUBKEY isn't set, so the published list can't be verified"
for key in "$PUBKEY" "${PUBKEY_SPARE:-}"; do
  if [ -n "$key" ] && minisign -V -q -P "$key" -m "$dir/tools.json" -x "$dir/tools.json.minisig"; then
    state verified "sequence $(jq .sequence "$dir/tools.json")"
    exit 0
  fi
done
unverified "the published tools.json isn't signed with the tools list key"