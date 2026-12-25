#!/usr/bin/env bash
# Sets up the dev channel's signing on GitHub. The owner runs it once, on a trusted machine
# (docs/dev-channel.md): a primary and a spare key pair, each with its own passphrase; the
# environment `dev`, which only master deploys to; the primary's secret key in it; both public
# keys as variables. The spare's secret key never leaves this machine.
#
# Usage: scripts/dev-channel/setup.sh --keep <new folder outside the repository> \
#          [--repo <owner/name>] [--replace] [--turn-on] [--dry-run]
# --replace overwrites what is there (installed dev builds trust the old keys), --turn-on sets
# GHOST_TV_DEV_PUBLISH=true, --dry-run only prints the steps.
# Needs gh (signed in, admin on the repository), git, minisign and openssl.
set -euo pipefail

usage="usage: setup.sh --keep <new folder> [--repo <owner/name>] [--replace] [--turn-on] [--dry-run]"
fail() { echo "setup: $*" >&2; exit 1; }
repo=quiet-ghost/ghost-tv keep= replace=false turn_on=false dry=false
while [ $# -gt 0 ]; do
  case $1 in
    --repo) repo=${2:?$usage}; shift ;;
    --keep) keep=${2:?$usage}; shift ;;
    --replace) replace=true ;;
    --turn-on) turn_on=true ;;
    --dry-run) dry=true ;;
    *) echo "$usage" >&2; exit 2 ;;
  esac
  shift
done
[[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || fail "--repo $repo isn't <owner/name>"

if [ "$dry" = true ]; then
  cat <<PLAN
Dry run: nothing is changed and no keys are made. A real run on $repo would:

1. Check that gh is signed in with admin on $repo, that minisign and openssl are installed, and
   that none of the variables or secrets below exists yet. Changes nothing.
2. Make a primary and a spare signing key pair, each with its own random passphrase, in the
   --keep folder, and check that each signs. On this machine only.
3. Create the environment "dev", which only the branch master may deploy to.
   Public: the repository shows the environment.
4. Store the primary key and its passphrase as the secrets DEV_MINISIGN_SECRET_KEY and
   DEV_MINISIGN_PASSWORD of that environment. Only its jobs can read them; nothing is public.
5. Set the variables GHOST_TV_DEV_PUBKEY and GHOST_TV_DEV_PUBKEY_SPARE to the public keys.
   Public: dev builds carry them and build logs show them.
$([ "$turn_on" = true ] &&
    echo "6. Set GHOST_TV_DEV_PUBLISH=true. Public: every merge to master then publishes a dev build." ||
    echo "Publishing is left as it is (--turn-on would set GHOST_TV_DEV_PUBLISH=true).")
PLAN
  exit 0
fi

[ -n "$keep" ] || { echo "$usage" >&2; exit 2; }
for tool in gh git minisign openssl; do
  command -v "$tool" > /dev/null || fail "$tool isn't installed; nothing was changed"
done
gh auth status --hostname github.com > /dev/null 2>&1 || fail "gh isn't signed in (gh auth login); nothing was changed"
admin=$(gh api "repos/$repo" --jq .permissions.admin) || fail "couldn't read $repo; nothing was changed"
[ "$admin" = true ] || fail "the account gh is signed in with has no admin on $repo; nothing was changed"

err=$(mktemp)
steps=()
finish() {
  local status=$?
  rm -f "$err"
  [ "$status" != 0 ] && [ ${#steps[@]} -gt 0 ] || return 0
  echo "setup: stopped partway. Done so far:" >&2
  printf '  - %s\n' "${steps[@]}" >&2
  echo "setup: fix what failed, then run it again with --replace and a new --keep folder: it starts over, with new keys." >&2
}
trap finish EXIT

# Whether GitHub has it; only its 404 means no.
there() {
  if gh api "$1" > /dev/null 2>"$err"; then return 0; fi
  grep -q "HTTP 404" "$err" || fail "couldn't read $1, so nothing was changed: $(cat "$err")"
  return 1
}
found=()
for name in GHOST_TV_DEV_PUBKEY GHOST_TV_DEV_PUBKEY_SPARE GHOST_TV_DEV_PUBLISH; do
  if there "repos/$repo/actions/variables/$name"; then found+=("the variable $name"); fi
done
for name in DEV_MINISIGN_SECRET_KEY DEV_MINISIGN_PASSWORD; do
  if there "repos/$repo/environments/dev/secrets/$name"; then found+=("the secret $name"); fi
done
if [ ${#found[@]} -gt 0 ] && [ "$replace" != true ]; then
  printf 'setup: %s exists already\n' "${found[@]}" >&2
  fail "nothing was changed. Installed dev builds trust the keys there now. To make new ones over them (those installs then need a fresh download), run again with --replace"
fi

# The keys stay out of every work tree of this repository.
here=$(cd "$(dirname "$0")" && pwd)
repository() { git -C "$1" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true; }
parent=$(dirname -- "$keep")
[ ! -e "$keep" ] || fail "--keep $keep exists already; name a new folder. Nothing was changed"
[ -d "$parent" ] || fail "--keep's parent folder $parent doesn't exist; nothing was changed"
if [ -n "$(repository "$parent")" ] && [ "$(repository "$parent")" = "$(repository "$here")" ]; then
  fail "--keep $keep is inside the repository, where keys could be committed; choose a folder outside it. Nothing was changed"
fi
umask 077
mkdir -m 700 -- "$keep"
keep=$(cd -- "$keep" && pwd)

# minisign 2 makes another kind of key than the app reads unless asked for Ed25519.
help=$(minisign -h 2>&1 || true)
kind=()
if [[ "$help" == *-E* ]]; then kind=(-E); fi
steps+=("made keys in $keep")
for name in dev dev-spare; do
  openssl rand -base64 32 > "$keep/$name.passphrase"
  passphrase=$(cat "$keep/$name.passphrase")
  printf '%s\n%s\n' "$passphrase" "$passphrase" | minisign -G ${kind[@]+"${kind[@]}"} -p "$keep/$name.pub" -s "$keep/$name.key" > /dev/null ||
    fail "minisign couldn't make the $name key"
  echo "ghost-tv dev channel key check" > "$keep/check"
  printf '%s\n' "$passphrase" | minisign -S -s "$keep/$name.key" -m "$keep/check" -x "$keep/check.minisig" > /dev/null ||
    fail "the $name key can't sign with its passphrase; nothing was uploaded"
  minisign -V -H -q -P "$(sed -n 2p "$keep/$name.pub")" -m "$keep/check" -x "$keep/check.minisig" ||
    fail "the $name key's signature doesn't verify; nothing was uploaded"
  rm "$keep/check" "$keep/check.minisig"
  echo "setup: made the $name key and checked that it signs"
done
unset passphrase

# The environment first, and read back: a secret stored before its branch rule could be read from
# any branch.
policies="repos/$repo/environments/dev/deployment-branch-policies"
rules() { gh api "$policies" --jq '.branch_policies[] | "\(.id) \(.type // "branch") \(.name)"'; }
printf '%s' '{"deployment_branch_policy":{"protected_branches":false,"custom_branch_policies":true}}' |
  gh api -X PUT "repos/$repo/environments/dev" --input - > /dev/null
steps+=("created or updated the environment dev")
listed=$(rules)
master=false
while read -r id type name; do
  [ -n "$id" ] || continue
  if [ "$type $name" = "branch master" ]; then
    master=true
  elif [ "$replace" = true ]; then
    gh api -X DELETE "$policies/$id" > /dev/null
    echo "setup: removed the environment's rule for the $type $name"
  else
    fail "the environment dev lets the $type $name deploy, which would give it the signing key. Remove that rule, or run with --replace"
  fi
done <<< "$listed"
[ "$master" = true ] || gh api -X POST "$policies" -f name=master -f type=branch > /dev/null
custom=$(gh api "repos/$repo/environments/dev" --jq '.deployment_branch_policy | "\(.protected_branches) \(.custom_branch_policies)"')
listed=$(rules | cut -d' ' -f2-)
[ "$custom" = "false true" ] && [ "$listed" = "branch master" ] ||
  fail "GitHub doesn't report the environment dev as limited to master ($custom; $listed), so no secret was stored"
echo "setup: the environment dev is limited to master"

# The secrets go on stdin, never on a command line.
gh secret set DEV_MINISIGN_SECRET_KEY -R "$repo" --env dev < "$keep/dev.key"
steps+=("stored the secret DEV_MINISIGN_SECRET_KEY")
tr -d '\n' < "$keep/dev.passphrase" | gh secret set DEV_MINISIGN_PASSWORD -R "$repo" --env dev
steps+=("stored the secret DEV_MINISIGN_PASSWORD")
gh variable set GHOST_TV_DEV_PUBKEY -R "$repo" --body "$(sed -n 2p "$keep/dev.pub")"
steps+=("set the variable GHOST_TV_DEV_PUBKEY")
gh variable set GHOST_TV_DEV_PUBKEY_SPARE -R "$repo" --body "$(sed -n 2p "$keep/dev-spare.pub")"
steps+=("set the variable GHOST_TV_DEV_PUBKEY_SPARE")
if [ "$turn_on" = true ]; then
  gh variable set GHOST_TV_DEV_PUBLISH -R "$repo" --body true
  echo "setup: publishing is on (GHOST_TV_DEV_PUBLISH=true)"
else
  echo "setup: GHOST_TV_DEV_PUBLISH is left as it is; publishing is on only when it is true"
fi

cat <<NEXT

Done. Next:
1. Put everything in $keep into your password manager (both keys, both passphrases), then delete
   the folder. The spare is for the day the primary leaks or is lost.
2. Publish the first dev build (or merge something): gh workflow run dev.yml --ref master -R $repo
$([ "$turn_on" = true ] || echo "   First turn publishing on: gh variable set GHOST_TV_DEV_PUBLISH -R $repo --body true")
To turn publishing off: gh variable set GHOST_TV_DEV_PUBLISH -R $repo --body false
NEXT
