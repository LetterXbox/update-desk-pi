#!/usr/bin/env bash
# The JavaScript tests, which `cargo test` does not run (owner decision 56;
# PLAN Task 28c Part D):
#   - the web page's scripts (`crates/ud-web/tests/js/*.test.js`, against
#     `crates/ud-web/static/`);
#   - the Pi extension (`assistant/pi-extension/test/*.test.ts`), which
#     Node runs as TypeScript by stripping its types: Node 22.18 or later.
#
# Usage: scripts/js-tests.sh
# It runs the `node` on PATH with Node's own test runner (`node --test`),
# needs no package installed, and exits non-zero if Node is missing or too
# old, if a suite has no test file, or if any test fails.
set -euo pipefail
cd "$(dirname "$0")/.."
shopt -s nullglob

node=$(command -v node) || {
  echo "js-tests: FAILED: node not found on PATH (Node 22.18 or later is needed)" >&2
  exit 1
}
version=$("$node" -p 'process.versions.node')
IFS=. read -r major minor _ <<<"$version"
if [ "$major" -lt 22 ] || { [ "$major" -eq 22 ] && [ "$minor" -lt 18 ]; }; then
  echo "js-tests: FAILED: Node $version is too old (22.18 or later runs the .ts tests)" >&2
  exit 1
fi

web=(crates/ud-web/tests/js/*.test.js)
ext=(assistant/pi-extension/test/*.test.ts)
[ "${#web[@]}" -gt 0 ] || { echo "js-tests: FAILED: no web test files" >&2; exit 1; }
[ "${#ext[@]}" -gt 0 ] || { echo "js-tests: FAILED: no extension test files" >&2; exit 1; }

echo "== web page scripts (Node $version)"
"$node" --test "${web[@]}"
echo "== Pi extension (Node $version)"
(cd assistant/pi-extension && "$node" --test "${ext[@]#assistant/pi-extension/}")
echo "js-tests: ok"
