#!/usr/bin/env bash
# Every cheap guardrail (scripts/guardrails.ts: arch-check, file size). The checks themselves
# are TypeScript run by Node >= 22.18 (or Bun), so they run the same on every platform.
set -euo pipefail
exec node "$(dirname "${BASH_SOURCE[0]}")/guardrails.ts" "$@"
