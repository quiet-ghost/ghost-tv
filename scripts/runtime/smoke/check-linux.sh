#!/usr/bin/env bash
# Checks an unpacked Linux runtime package resolves on this machine without the build host:
# every library and program in it finds each dependency, the package's own libraries
# resolve to the package (RUNPATH $ORIGIN), and the rest come from the system. Lists the system
# libraries the package links directly.
#
#   scripts/runtime/smoke/check-linux.sh <package-dir>
set -euo pipefail
dir=$(cd "${1:?usage: check-linux.sh <package-dir>}" && pwd)
status=0
declare -A system=()
for f in "$dir"/lib/*.so.* "$dir"/bin/*; do
  [[ -L $f ]] && continue
  rel=${f#"$dir"/}
  runpath=$(readelf -d "$f" | sed -n 's/.*(RUNPATH).*\[\(.*\)\]/\1/p')
  case $rel in
    lib/*) want='$ORIGIN' ;;
    *) want='$ORIGIN/../lib' ;;
  esac
  if [[ $runpath != "$want" ]]; then
    echo "FAIL: $rel has RUNPATH '${runpath}', expected '$want'"; status=1
  fi
  while read -r lib _ path _; do
    if [[ $path == "not" ]]; then
      echo "FAIL: $rel needs $lib, which isn't on this system or in the package"; status=1
    elif [[ -e $dir/lib/$lib ]]; then
      [[ $(readlink -f "$path") == "$(readlink -f "$dir/lib/$lib")" ]] || {
        echo "FAIL: $rel resolves $lib to $path instead of the package's"; status=1; }
    fi
  done < <(ldd "$f" | grep '=>')
  while read -r lib; do
    [[ -e $dir/lib/$lib ]] || system[$lib]=$(ldd "$f" | awk -v l="$lib" '$1 == l { print $3 }')
  done < <(readelf -d "$f" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
done
echo "Linked directly from the system:"
for lib in $(printf '%s\n' "${!system[@]}" | sort); do echo "  $lib => ${system[$lib]}"; done
if [[ $status == 0 ]]; then echo "check-linux: every dependency resolves"; fi
exit "$status"
