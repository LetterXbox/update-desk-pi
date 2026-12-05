#!/bin/sh
# PLAN Task 33 Batch 1: installs tests/vm/make-repo.sh's sources on the test
# VM, as root. Usage: vm-setup.sh REPO_TARBALL SUITE
#   - the signed source at /srv/udpi-repo, deb822, Signed-By the synthetic
#     key, the suite SUITE (s1, s2 or s3);
#   - udpi-demo-a, -b and -c at 1.0-1, from the pool, enabled and running.
# Run again with another suite to switch; the installed packages stay.
set -eu
tarball=${1:?usage: vm-setup.sh REPO_TARBALL SUITE}
suite=${2:?usage: vm-setup.sh REPO_TARBALL SUITE}
umask 022
mkdir -p /srv/udpi-repo
tar -C /srv/udpi-repo -xzf "$tarball"
install -m 644 /srv/udpi-repo/udpi-demo.pgp /usr/share/keyrings/udpi-demo.pgp
cat > /etc/apt/sources.list.d/udpi-demo.sources <<SRC
Types: deb
URIs: copy:/srv/udpi-repo/repo
Suites: $suite
Components: main
Signed-By: /usr/share/keyrings/udpi-demo.pgp
SRC
for p in udpi-demo-a udpi-demo-b udpi-demo-c; do
  if ! dpkg-query -W -f '${Status}' "$p" 2>/dev/null | grep -q 'install ok installed'; then
    dpkg -i "/srv/udpi-repo/repo/pool/${p}_1.0-1_all.deb" >/dev/null
  fi
done
LC_ALL=C apt-get -q=2 -o APT::Update::Error-Mode=any update
echo "vm-setup: suite $suite"
