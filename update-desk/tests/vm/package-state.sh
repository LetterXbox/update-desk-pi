#!/bin/sh
# PLAN Task 33 Batch 1: the host's package state, read with the host's own
# tools, so a case can show what changed outside the desk (DESIGN 15.5:
# "outside the desk means observed with the host's own tools").
# Usage: package-state.sh > before.txt; ...; package-state.sh | diff before.txt -
set -eu
LC_ALL=C dpkg-query -W -f '${Package}\t${Version}\t${db:Status-Abbrev}\n' | sort
for u in udpi-demo-a udpi-demo-b udpi-demo-c; do
  printf '%s.service\t%s\t%s\n' "$u" "$(systemctl is-active "$u.service" 2>/dev/null || true)" \
    "$(cat "/run/$u.version" 2>/dev/null || echo -)"
done
