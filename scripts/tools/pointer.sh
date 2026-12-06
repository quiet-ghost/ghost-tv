#!/usr/bin/env bash
# Moves the pointer, the file `latest` on the tools-list branch, to <sequence>, in one commit
# pushed without force to refs/heads/tools-list (never another branch). Creates the branch, with
# no history, when it is missing. A pointer already at or past <sequence> is left as it is (an
# earlier attempt of this run, or a later run, moved it).
#
# Usage: GH_REPO=<owner/name> [GH_TOKEN=…] [REMOTE=<git url>] scripts/tools/pointer.sh <sequence>
# Needs git.
set -euo pipefail

sequence=${1:?usage: pointer.sh <sequence>}
[[ "$sequence" =~ ^[1-9][0-9]{0,11}$ ]] || { echo "::error::pointer: $sequence isn't a sequence"; exit 1; }
remote=${REMOTE:-https://github.com/$GH_REPO.git}
branch=tools-list
fail() { echo "::error::pointer: $*. The release tools-$sequence is published; installs move to it once the pointer does: run this job again."; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The token goes to git through its environment, never on a command line (/proc/*/cmdline).
if [ -n "${GH_TOKEN:-}" ] && [[ "$remote" == https://github.com/* ]]; then
  GIT_CONFIG_COUNT=1
  GIT_CONFIG_KEY_0=http.https://github.com/.extraheader
  GIT_CONFIG_VALUE_0="AUTHORIZATION: basic $(printf 'x-access-token:%s' "$GH_TOKEN" | base64 -w0)"
  export GIT_CONFIG_COUNT GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0
fi
git() { command git -C "$work" "$@"; }
git init -q
git config user.name "github-actions[bot]"
git config user.email "41898282+github-actions[bot]@users.noreply.github.com"

status=0
git ls-remote --exit-code --heads "$remote" "$branch" >/dev/null || status=$?
case $status in
  0)
    git fetch -q --depth 1 "$remote" "refs/heads/$branch" || fail "couldn't fetch $branch"
    git checkout -q -B "$branch" FETCH_HEAD
    current=$(head -c 64 "$work/latest" 2>/dev/null | tr -d '\n' || true)
    if [[ "$current" =~ ^[1-9][0-9]{0,11}$ ]] && [ "$current" -ge "$sequence" ]; then
      echo "pointer: already at $current, at or past $sequence; left as it is"
      exit 0
    fi
    ;;
  2)
    echo "pointer: creating the branch $branch"
    git checkout -q --orphan "$branch"
    ;;
  *) fail "couldn't read $remote" ;;
esac
printf '%s\n' "$sequence" > "$work/latest"
git add latest
git commit -q -m "tools: list $sequence"
git push -q "$remote" "HEAD:refs/heads/$branch" || fail "the push to $branch was refused (the token needs contents: write, and no ruleset may block it; or the branch moved meanwhile)"
pushed=$(git rev-parse HEAD)
[ "$(git ls-remote --heads "$remote" "$branch" | cut -f1)" = "$pushed" ] || fail "$branch isn't at the commit just pushed"
echo "pointer: $branch/latest is $sequence (commit $pushed)"