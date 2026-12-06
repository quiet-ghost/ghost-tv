#!/usr/bin/env bash
# Creates the bridge network the smoke container runs on and keeps it from what the runner can
# reach but a downloaded program shouldn't: the cloud's metadata address (169.254.169.254), the
# Azure host address (168.63.129.16, except its DNS, which the runner's resolver uses), and the
# runner itself, through the bridge or any of its addresses. Ordinary internet access stays.
# Rules go in DOCKER-USER (Docker's hook for forwarded traffic, evaluated first) and INPUT.
# Prints the rules on stderr, and `subnet=` and `gateway=` on stdout for GITHUB_OUTPUT; the
# isolation probe checks that those addresses don't answer.
#
# Usage: scripts/tools/smoke-network.sh <network name>
# Needs docker, and sudo for iptables (as on GitHub's hosted runners).
set -euo pipefail

name=${1:?usage: smoke-network.sh <network name>}
fail() { echo "::error::smoke-network: $*" >&2; exit 1; }

docker network create --driver bridge "$name" >/dev/null || fail "couldn't create the network $name"
subnet=$(docker network inspect "$name" --format '{{(index .IPAM.Config 0).Subnet}}')
gateway=$(docker network inspect "$name" --format '{{(index .IPAM.Config 0).Gateway}}')
[[ "$subnet" =~ ^[0-9.]+/[0-9]+$ ]] && [[ "$gateway" =~ ^[0-9.]+$ ]] || fail "$name has no IPv4 subnet and gateway ($subnet, $gateway)"

rule() { sudo iptables -I "$@" || fail "iptables refused: $*"; }
# Inserted at the top, so the last one inserted is evaluated first.
rule DOCKER-USER 1 -s "$subnet" -d 169.254.169.254 -j DROP
rule DOCKER-USER 1 -s "$subnet" -d 168.63.129.16 -j DROP
rule DOCKER-USER 1 -s "$subnet" -d 168.63.129.16 -p udp --dport 53 -j RETURN
rule DOCKER-USER 1 -s "$subnet" -d 168.63.129.16 -p tcp --dport 53 -j RETURN
rule INPUT 1 -s "$subnet" -j DROP
{
  echo "smoke-network: $name, $subnet, gateway $gateway; rules:"
  sudo iptables -S DOCKER-USER | grep -F -- "$subnet"
  sudo iptables -S INPUT | grep -F -- "$subnet"
} >&2
echo "subnet=$subnet"
echo "gateway=$gateway"