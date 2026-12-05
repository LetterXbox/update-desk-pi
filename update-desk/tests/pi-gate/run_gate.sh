#!/bin/bash
# Pi compatibility gate runner (PLAN Task 0b). Gate tooling, not product code.
#
# Usage: PI_CLI=<path to pi's dist/bundle/cli.js> OUT=<scratch dir> \
#          run_gate.sh <spec.json>...
#
# Each spec runs in its own user + network namespace (no external network)
# with loopback brought up, so Pi can reach only the loopback providers.
# OUT must be a scratch directory outside the repository: runs write the
# synthetic key and full request captures there.
set -euo pipefail
: "${PI_CLI:?set PI_CLI}" "${OUT:?set OUT}"
H=$(cd "$(dirname "$0")" && pwd)
NODE=$(command -v node)
mkdir -p "$OUT"
for spec in "$@"; do
  label=$(basename "$spec" .json)
  echo "== $label"
  unshare -rn /bin/bash -c '/usr/bin/ip link set lo up && exec "$0" "$1/gate.mjs" "$2" "$3" "$4"' \
    "$NODE" "$H" "$spec" "$OUT" "$PI_CLI" || echo "gate.mjs failed for $label"
done
