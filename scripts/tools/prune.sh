#!/usr/bin/env bash
# Deletes old `tools-*` releases after a list is published and the pointer moved: the published
# ones verify listed (DELETE: not the new or the previous list's, nor any either points into),
# with their tags, and drafts of `tools-*` releases not in KEEP (never published, so nothing names
# them). Only with a verified previous list (PREVIOUS=verified); otherwise nothing. A deleted
# immutable release's tag name can't be used again, which is fine: sequences never repeat.
#
# Usage: GH_REPO=<owner/name> PREVIOUS=verified|… KEEP="<tags>" DELETE="<tags>" scripts/tools/prune.sh
# Needs gh (GH_TOKEN set, contents: write) and jq.
set -euo pipefail

fail() { echo "::error::prune: $*. The new list is published; the next run tries again."; exit 1; }
err=$(mktemp)
trap 'rm -f "$err"' EXIT
if [ "${PREVIOUS:-}" != verified ]; then
  echo "prune: no verified previous list, so nothing is deleted"
  exit 0
fi
kept() { case " ${KEEP:?} " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }
releases=$(gh api --paginate "repos/$GH_REPO/releases?per_page=100" 2>"$err") || fail "couldn't list the releases: $(cat "$err")"
releases=$(jq -s 'add' <<< "$releases")

for tag in ${DELETE:-}; do
  [[ "$tag" =~ ^tools-[1-9][0-9]{0,11}$ ]] || fail "$tag isn't a tools release"
  if kept "$tag"; then echo "prune: $tag is kept"; continue; fi
  for id in $(jq -r --arg tag "$tag" '.[] | select(.tag_name == $tag) | .id' <<< "$releases"); do
    gh api -X DELETE "repos/$GH_REPO/releases/$id" >/dev/null 2>"$err" || grep -q "HTTP 404" "$err" || fail "couldn't delete $tag: $(cat "$err")"
  done
  gh api -X DELETE "repos/$GH_REPO/git/refs/tags/$tag" >/dev/null 2>"$err" || grep -qE "HTTP (404|422)" "$err" || fail "couldn't delete the tag $tag: $(cat "$err")"
  echo "prune: deleted $tag"
done
while IFS=$'\t' read -r id tag; do
  [ -n "$id" ] || continue
  kept "$tag" && continue
  gh api -X DELETE "repos/$GH_REPO/releases/$id" >/dev/null 2>"$err" || grep -q "HTTP 404" "$err" || fail "couldn't delete the draft $tag: $(cat "$err")"
  echo "prune: deleted the draft $tag, which was never published"
done < <(jq -r '.[] | select(.draft and (.tag_name | test("^tools-[1-9][0-9]{0,11}$"))) | [.id, .tag_name] | @tsv' <<< "$releases")