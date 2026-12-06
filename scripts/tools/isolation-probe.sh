#!/bin/sh
# Runs inside the smoke container (scripts/tools/contained.sh): checks what a downloaded program
# there could reach, prints each finding, and exits 1 if any isn't as intended.
#
# Usage (in the container):
#   sh /smoke/scripts/tools/isolation-probe.sh <runner process id> <the network's gateway>
runner=${1:-}
gateway=${2:-}
failed=0
ok() { printf 'ok    %s: %s\n' "$1" "$2"; }
bad() { printf 'FAIL  %s: %s\n' "$1" "$2"; failed=1; }

uid=$(id -u)
if [ "$uid" = 65534 ]; then ok user "uid 65534 (nobody)"; else bad user "uid $uid"; fi
caps=$(awk '/^CapEff/ { print $2 }' /proc/self/status)
if [ "$caps" = 0000000000000000 ]; then ok capabilities "none (CapEff $caps)"; else bad capabilities "CapEff $caps"; fi
nnp=$(awk '/^NoNewPrivs/ { print $2 }' /proc/self/status)
if [ "$nnp" = 1 ]; then ok "no new privileges" "set"; else bad "no new privileges" "NoNewPrivs $nnp"; fi
if [ -z "$runner" ]; then bad "runner process" "no process id given"
elif [ -e "/proc/$runner" ]; then bad "runner process" "/proc/$runner is visible"
else ok "runner process" "/proc/$runner (the runner's worker) isn't visible"; fi
pids=0
for _ in /proc/[0-9]*; do pids=$((pids + 1)); done
ok processes "$pids visible, this container's own"
sockets=
for s in /var/run/docker.sock /run/docker.sock /run/containerd/containerd.sock /run/podman/podman.sock; do
  if [ -e "$s" ]; then sockets="$sockets $s"; fi
done
if [ -z "$sockets" ]; then ok "container sockets" none; else bad "container sockets" "$sockets"; fi
if command -v sudo >/dev/null 2>&1; then bad sudo "present"; else ok sudo absent; fi
leaked=$(env | grep -c -E '^(ACTIONS|GITHUB|RUNNER)_' || true)
if [ "$leaked" = 0 ]; then ok "runner variables" "none (ACTIONS_*, GITHUB_*, RUNNER_*)"; else bad "runner variables" "$leaked set"; fi
if touch /probe 2>/dev/null; then bad "root filesystem" writable; else ok "root filesystem" read-only; fi
if touch /in/probe 2>/dev/null; then bad inputs writable; else ok inputs read-only; fi
if touch /smoke/scripts/tools/probe 2>/dev/null; then bad scripts writable; else ok scripts read-only; fi
# Every mount outside the kernel's own (/proc, /sys, /dev): exactly these, and only /out (from
# the runner) and /tmp (the container's own tmpfs) writable.
mounts=$(awk '{ fs = ""; for (i = 7; i <= NF; i++) if ($i == "-") { fs = $(i + 1); break } print $5, substr($6, 1, 2), fs }' /proc/self/mountinfo \
  | grep -v -E '^/(proc|sys|dev)(/| )' | sort)
expected="/ /etc/hostname /etc/hosts /etc/resolv.conf /in /out /smoke/node_modules /smoke/package.json /smoke/scripts/tools /tmp /usr/sbin/docker-init"
found=$(echo "$mounts" | cut -d' ' -f1 | tr '\n' ' ' | sed 's/ $//')
if [ "$found" = "$expected" ]; then ok mounts "exactly: $found"; else bad mounts "$found (expected: $expected)"; fi
writable=$(echo "$mounts" | awk '$2 == "rw" { print $1 "(" $3 ")" }' | tr '\n' ' ' | sed 's/ $//')
if echo "$writable" | grep -q -x -E '/out\([a-z0-9]+\) /tmp\(tmpfs\)'; then ok "writable mounts" "only $writable"
else bad "writable mounts" "$writable (expected only /out, and /tmp as tmpfs)"; fi
if touch /out/probe 2>/dev/null; then rm -f /out/probe; ok "/out" writable; else bad "/out" "not writable"; fi

# The network: nothing answers at the metadata addresses or on the runner; the internet does.
reach() {
  node -e 'const s = require("node:net").connect({ host: process.argv[1], port: Number(process.argv[2]), timeout: 3000 });
    s.on("connect", () => { console.log("connected"); process.exit(0); });
    s.on("timeout", () => { console.log("timed out"); process.exit(0); });
    s.on("error", (e) => { console.log(e.code); process.exit(0); });' "$1" "$2"
}
blocked() {
  result=$(reach "$1" "$2")
  case $result in
    connected | ECONNREFUSED) bad "$3" "$1:$2 answered ($result)" ;;
    *) ok "$3" "$1:$2 unreachable ($result)" ;;
  esac
}
blocked 169.254.169.254 80 "metadata address"
blocked 168.63.129.16 80 "Azure host address"
blocked 168.63.129.16 32526 "Azure host agent"
if [ -n "$gateway" ]; then blocked "$gateway" 80 "the runner, through the bridge"; else bad "the runner, through the bridge" "no gateway given"; fi
result=$(reach github.com 443)
if [ "$result" = connected ]; then ok internet "github.com:443 connected"; else bad internet "github.com:443: $result"; fi
exit "$failed"