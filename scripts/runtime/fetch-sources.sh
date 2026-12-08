#!/usr/bin/env bash
# Downloads and verifies the runtime's pinned inputs (scripts/runtime/sources.txt) for one platform.
#
#   scripts/runtime/fetch-sources.sh <linux|windows> <dir>              fetch, verify, keep in <dir>
#   scripts/runtime/fetch-sources.sh --print-sha <linux|windows> <dir>  as above, printing digests
#                                                                        instead of checking them
#
# A file already in <dir> with the right digest is kept, so <dir> can be a cache. A mismatch fails
# the run and removes nothing else. "git" entries are cloned with their submodules at the pinned
# commit and packed into a reproducible <name>-<version>.tar.gz, every time: only the commit is
# pinned, so a tarball already in <dir> couldn't be checked.
set -euo pipefail

print_sha=0
if [[ ${1:-} == --print-sha ]]; then print_sha=1; shift; fi
platform=${1:?usage: fetch-sources.sh [--print-sha] <linux|windows> <dir>}
dest=${2:?usage: fetch-sources.sh [--print-sha] <linux|windows> <dir>}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
mkdir -p "$dest"

sha256() { sha256sum "$1" | cut -d' ' -f1; }

# Packs a directory into a tarball whose bytes depend only on the files (sorted, fixed owner and
# mtime, no gzip timestamp), so anyone cloning the same commit gets the same digest.
pack_tree() {
  local dir=$1 out=$2
  tar -C "$(dirname "$dir")" --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    --format=gnu --exclude-vcs -cf - "$(basename "$dir")" | gzip -9n >"$out"
}

fetch_git() {
  local name=$1 version=$2 commit=$3 urls=$4 out=$5 tmp url
  tmp=$(mktemp -d)
  for url in ${urls//|/ }; do
    if git -c advice.detachedHead=false clone --quiet --depth 1 --branch "v$version" \
         --recurse-submodules --shallow-submodules "$url" "$tmp/$name-$version"; then
      break
    fi
    echo "fetch-sources: clone of $url failed, trying the next mirror" >&2
    rm -rf "${tmp:?}/$name-$version"
  done
  [[ -d $tmp/$name-$version ]] || { echo "fetch-sources: could not clone $name $version from any of: $urls" >&2; return 1; }
  local got
  got=$(git -C "$tmp/$name-$version" rev-parse HEAD)
  if [[ $print_sha == 1 ]]; then
    echo "$name $version commit $got"
  elif [[ $got != "$commit" ]]; then
    echo "fetch-sources: $name tag v$version is commit $got, sources.txt pins $commit." \
         "The tag moved upstream: check why before updating the pin." >&2
    rm -rf "$tmp"; return 1
  fi
  # Record the submodule commits inside the tarball, since .git is left out.
  git -C "$tmp/$name-$version" submodule status --recursive >"$tmp/$name-$version/SUBMODULES.txt"
  pack_tree "$tmp/$name-$version" "$out.part"
  mv "$out.part" "$out"
  rm -rf "$tmp"
}

fetch_url() {
  local name=$1 sha=$2 urls=$3 out=$4 url got
  for url in ${urls//|/ }; do
    if curl -fsSL --retry 4 --retry-delay 5 --connect-timeout 30 -o "$out.part" "$url"; then
      got=$(sha256 "$out.part")
      if [[ $print_sha == 1 ]]; then echo "$name $got $url"; mv "$out.part" "$out"; return 0; fi
      if [[ $got == "$sha" ]]; then mv "$out.part" "$out"; return 0; fi
      echo "fetch-sources: $url has SHA-256 $got, sources.txt pins $sha; trying the next mirror" >&2
    else
      echo "fetch-sources: download of $url failed, trying the next mirror" >&2
    fi
    rm -f "$out.part"
  done
  echo "fetch-sources: no mirror of $name gave the pinned file (SHA-256 $sha). Nothing else in $dest" \
       "was changed; retry later, or check whether upstream replaced the file." >&2
  return 1
}

while read -r name version kind platforms sha urls; do
  [[ -z $name || $name == \#* ]] && continue
  [[ ,$platforms, == *",$platform,"* ]] || continue
  if [[ $kind == git ]]; then
    out=$dest/$name-$version.tar.gz
    fetch_git "$name" "$version" "$sha" "$urls" "$out"
  else
    first=${urls%%|*}
    out=$dest/${first##*/}
    if [[ -s $out && $print_sha == 0 && $(sha256 "$out") == "$sha" ]]; then continue; fi
    fetch_url "$name" "$sha" "$urls" "$out"
  fi
done <"$here/sources.txt"
