#!/usr/bin/env bash
# Moves a pointer, the file `latest` on the branch $BRANCH, to <number>, in one commit pushed
# without force to that branch (never another). Creates the branch, with no history, when it is
# missing. A pointer already at or past <number> is left as it is (an earlier attempt of this run,
# or a later run, moved it). A refused push is tried again from a fresh read of the branch, five
# times in all, so publishers that push at once can't lose the newer number or move it back. The
# branch is read back after the push, again after each of GITHUB_LAG_WAITS (seconds) while GitHub
# still shows it as it was.
#
# Usage: BRANCH=<branch> RELEASE=<tag> MESSAGE=<commit message> GH_REPO=<owner/name> [GH_TOKEN=…] \
#          [REMOTE=<git url>] scripts/release/pointer.sh <number>
# Needs git.
set -euo pipefail

number=${1:?usage: pointer.sh <number>}
[[ "$number" =~ ^[1-9][0-9]{0,11}$ ]] || { echo "::error::pointer: $number isn't a number" >&2; exit 1; }
remote=${REMOTE:-https://github.com/$GH_REPO.git}
branch=${BRANCH:?}
release=${RELEASE:?}
message=${MESSAGE:?}
fail() { echo "::error::pointer: $*. The release $release is published; installs move to it once the pointer does: run this job again." >&2; exit 1; }

read -ra waits <<< "${GITHUB_LAG_WAITS:-1 2 4 8 15}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The token goes to git through its environment, never on a command line (/proc/*/cmdline).
if [ -n "${GH_TOKEN:-}" ] && [[ "$remote" == https://github.com/* ]]; then
  GIT_CONFIG_COUNT=1
  GIT_CONFIG_KEY_0=http.https://github.com/.extraheader
  GIT_CONFIG_VALUE_0="AUTHORIZATION: basic $(printf 'x-access-token:%s' "$GH_TOKEN" | base64 -w0)"
  export GIT_CONFIG_COUNT GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0
fi
git() { command git -C "$work/repo" "$@"; }

# The number the branch names now, or nothing; leaves its commit checked out. Status 1 when it
# can't be fetched.
read_branch() {
  git fetch -q --depth 1 "$remote" "refs/heads/$branch" && git checkout -q -f -B "$branch" FETCH_HEAD || return 1
  current=$(head -c 64 "$work/repo/latest" 2>/dev/null | tr -d '\n' || true)
  [[ "$current" =~ ^[1-9][0-9]{0,11}$ ]] || current=
}

attempts=5
for attempt in $(seq "$attempts"); do
  rm -rf "$work/repo"
  mkdir "$work/repo"
  git init -q
  git config user.name "github-actions[bot]"
  git config user.email "41898282+github-actions[bot]@users.noreply.github.com"

  status=0
  git ls-remote --exit-code --heads "$remote" "$branch" >/dev/null || status=$?
  case $status in
    0)
      read_branch || fail "couldn't fetch $branch"
      if [ -n "$current" ] && [ "$current" -ge "$number" ]; then
        echo "pointer: already at $current, at or past $number; left as it is"
        exit 0
      fi
      ;;
    2)
      echo "pointer: creating the branch $branch"
      git checkout -q --orphan "$branch"
      ;;
    *) fail "couldn't read $remote" ;;
  esac
  printf '%s\n' "$number" > "$work/repo/latest"
  git add latest
  git commit -q -m "$message"
  git push -q "$remote" "HEAD:refs/heads/$branch" && break
  [ "$attempt" -lt "$attempts" ] || fail "the push to $branch was refused (the token needs contents: write, and no ruleset may block it; or the branch moved meanwhile)"
  echo "pointer: the push to $branch was refused; reading it again"
  sleep 1
done
pushed=$(git rev-parse HEAD)
there=
for wait in 0 "${waits[@]}"; do
  sleep "$wait"
  head=$(git ls-remote --heads "$remote" "$branch" | cut -f1) || fail "couldn't read $remote after the push of $pushed to $branch"
  if [ "$head" = "$pushed" ]; then there=true; break; fi
  # Another publisher may have moved it on since.
  if [ -n "$head" ] && read_branch && [ -n "$current" ] && [ "$current" -ge "$number" ]; then there=true; break; fi
done
[ "$there" = true ] || fail "GitHub took the push of $pushed to $branch, but still shows the branch at ${head:-nothing}"
echo "pointer: $branch/latest is $number (commit $pushed)"
