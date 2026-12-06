#!/bin/sh
# Runs inside the smoke container (scripts/tools/contained.sh): checks what a downloaded program
# there could reach, prints each finding, and exits 1 if any isn't as intended.
#
# Usage (in the container): sh /smoke/scripts/tools/isolation-probe.sh <runner process id>
runner=${1:-}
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
mounts=$(awk '{ print $5 }' /proc/self/mountinfo | grep -E '^/(in|out|smoke)' | sort | tr '\n' ' ')
ok "mounts from the runner" "$mounts"
exit "$failed"