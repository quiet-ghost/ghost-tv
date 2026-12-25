#!/usr/bin/env bash
# Deletes old dev builds once the pointer has moved. The 10 newest published ones are kept, and
# always the pointed-at one and anything newer. Only releases publish.sh made are touched: the tag
# exactly dev-<number>, a prerelease, by the workflow's token, with the hidden line in its notes;
# their drafts only after a day, as a slower run may be filling one. A failure is a warning: the
# build is out, and the next run tries again. GitHub may still show the list or the pointer as they
# were before this run: that only keeps a build too many, as what's missing or older deletes less.
#
# Usage: GH_REPO=<owner/name> scripts/dev-channel/prune.sh
# Needs gh (GH_TOKEN set, contents: write) and jq.
set -euo pipefail

warn() { echo "::warning::prune: $*. The build is published; the next run tries again."; }
err=$(mktemp)
trap 'rm -f "$err"' EXIT

releases=$(gh api --paginate "repos/$GH_REPO/releases?per_page=100" 2>"$err") || { warn "couldn't list the releases: $(cat "$err")"; exit 0; }
pointer=$(gh api "repos/$GH_REPO/contents/latest?ref=dev-channel" 2>"$err") || { warn "couldn't read the pointer, so nothing is deleted: $(cat "$err")"; exit 0; }
pointed=$(jq -r '.content // ""' <<< "$pointer" | base64 -d | head -c 32 | tr -d '\n' || true)
[[ "$pointed" =~ ^[1-9][0-9]{0,11}$ ]] || { warn "the pointer isn't a build number, so nothing is deleted"; exit 0; }

old=$(jq -rs --argjson pointed "$pointed" '
  [ (add // [])[]
    | select((.id | type) == "number" and (.tag_name | test("^dev-[1-9][0-9]{0,11}$")) and .prerelease and .author.login == "github-actions[bot]"
        and ((.body // "") | contains("<!-- ghost-tv-dev-channel -->")))
    | . + { number: (.tag_name[4:] | tonumber) } ] as $ours
  # created_at is the commit date on GitHub, so a draft is as old as the last thing done to it.
  | def touched: [.created_at, .updated_at, (.assets[] | .created_at, .updated_at)] | map(select(. != null)) | max | fromdate;
    ([$ours[] | select(.draft | not)] | sort_by(.number) | reverse | .[10:])
    + [$ours[] | select(.draft and now - touched > 86400)]
  | .[] | select(.number < $pointed) | [.id, .tag_name, .draft] | @tsv
' <<< "$releases") || { warn "couldn't read the list of releases, so nothing is deleted"; exit 0; }
[ -n "$old" ] || { echo "prune: nothing to delete"; exit 0; }

while IFS=$'\t' read -r id tag draft; do
  if ! gh api -X DELETE "repos/$GH_REPO/releases/$id" > /dev/null 2>"$err" && ! grep -q "HTTP 404" "$err"; then
    warn "couldn't delete $tag: $(cat "$err")"
    continue
  fi
  # A draft has no tag of its own.
  if [ "$draft" = true ]; then
    echo "prune: deleted the draft $tag, which was never published"
    continue
  fi
  if ! gh api -X DELETE "repos/$GH_REPO/git/refs/tags/$tag" > /dev/null 2>"$err" && ! grep -qE "HTTP (404|422)" "$err"; then
    warn "deleted the release $tag but not its tag: $(cat "$err")"
    continue
  fi
  echo "prune: deleted $tag"
done <<< "$old"
