#!/usr/bin/env bash
# PLAN Task 33 Batch 1: the test VM's synthetic apt sources (DESIGN 15.5's
# acceptance cases). Run on any Debian machine with dpkg-deb,
# apt-ftparchive and gpg, of the test VM's architecture (each demo service
# runs a copy of the build machine's own `sleep`, though its package says
# `all`); everything it makes is synthetic and throwaway, its signing key
# included.
#
# Usage: tests/vm/make-repo.sh OUT_DIR
#
# It writes OUT_DIR/udpi-repo.tar.gz, holding:
#   - repo/pool: the demo packages, each a tiny service:
#       udpi-demo-a 1.0-1, 1.1-1 (good), 1.2-1 (its service fails at
#       start), 1.3-1, 1.4-1 (good); udpi-demo-b 1.0-1, 1.1-1, 1.2-1,
#       1.3-1 (good); udpi-demo-c 1.0-1, 1.1-1, 1.2-1, 1.3-1 (good);
#       review P328: udpi-demo-d 1.0-1, 1.1-1 (good), each Pre-Depending
#       on udpi-demo-pre at its own version (1.0-1, 1.1-1), so apt calls
#       dpkg more than once for d's upgrade (unpack and configure the
#       pre-dependency, then unpack d);
#   - repo/dists/s1 (signed): a 1.1-1, b 1.1-1, c 1.1-1, d and pre 1.1-1
#     (A1, A3; review P328's multi-dpkg case);
#   - repo/dists/s2 (signed): a 1.2-1 (failing), b 1.1-1, c 1.1-1 (A6,
#     A15, A7);
#   - repo/dists/s3 (signed): c 1.1-1 only (later batches: another suite);
#   - repo/dists/s4 (signed): a 1.3-1, b 1.2-1, c 1.2-1 (A12);
#   - repo/dists/s5 (signed): a 1.4-1, b 1.3-1, c 1.3-1 (A13, A14);
#     every version's start or configuration a case can slow down on the
#     host with /etc/udpi-slow-start or /etc/udpi-slow-postinst (seconds);
#     each suite also lists every 1.0-1;
#   - repo/dists/s6 (signed): every 1.0-1, and the system packages
#     udpi-sys-base, -lib, -app, -new and -hold at 1.0 and 1.1, and
#     udpi-sys-old 1.0: app 1.1 needs lib 1.1, new 1.1 breaks old, hold 1.1
#     needs a package no suite has;
#   - unsigned/dists/s1 (no signature): a 1.1-1 (A20, Batch 6);
#   - udpi-demo.pgp: the public key the signed suites verify against.
set -euo pipefail
out=${1:?usage: make-repo.sh OUT_DIR}
umask 022
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export GNUPGHOME="$work/gnupg"
mkdir -m 700 "$GNUPGHOME"
gpg --batch --quiet --passphrase '' --quick-gen-key \
  'udpi synthetic test source <test@example.invalid>' ed25519 sign 1y 2>/dev/null

repo="$work/repo"
mkdir -p "$repo/pool"

# One package: name, version, whether its service fails, and (review
# P328) an optional Pre-Depends field.
deb() {
  local name=$1 version=$2 fails=$3 predepends=${4:-} root="$work/build/$1_$2"
  mkdir -p "$root/DEBIAN" "$root/usr/lib/systemd/system" "$root/usr/share/$name" \
    "$root/usr/libexec/$name"
  # PLAN Task 33 Batch 3: the service runs its own executable (a copy of
  # sleep), so a card's `process { exe }` check names it alone; a version
  # installed under a running service leaves that process on a replaced
  # executable until the service restarts.
  cp /usr/bin/sleep "$root/usr/libexec/$name/$name-daemon"
  chmod 755 "$root/usr/libexec/$name/$name-daemon"
  cat > "$root/DEBIAN/control" <<CTRL
Package: $name
Version: $version
Architecture: all
Maintainer: synthetic <test@example.invalid>
Description: synthetic test service for the update desk
CTRL
  if [ -n "$predepends" ]; then
    echo "Pre-Depends: $predepends" >> "$root/DEBIAN/control"
  fi
  # The running service writes the version it started from, so a case can
  # show the desk restarted it (review P317-C5).
  local exec="/bin/sh -c 'cat /usr/share/$name/VERSION > /run/$name.version; exec /usr/libexec/$name/$name-daemon infinity'"
  if [ "$fails" = fails ]; then exec="/usr/bin/false"; fi
  cat > "$root/usr/lib/systemd/system/$name.service" <<UNIT
[Unit]
Description=$name (synthetic test service)

[Service]
# PLAN Task 33 Batch 2: a start the case makes slow on the host, so a
# Stop can meet the desk's restart (A13); the doubled dollar is systemd's
# own escape for one.
ExecStartPre=/bin/sh -c 'if [ -s /etc/udpi-slow-start ]; then sleep "\$\$(cat /etc/udpi-slow-start)"; fi'
ExecStart=$exec

[Install]
WantedBy=multi-user.target
UNIT
  echo "$version" > "$root/usr/share/$name/VERSION"
  # Enabled and started on a first install only: an upgrade does not
  # restart the service (review P317-C5), so only the desk's own restart
  # starts the new version; a failing start is what its health check finds.
  cat > "$root/DEBIAN/postinst" <<'POST'
#!/bin/sh
set -e
# PLAN Task 33 Batch 2: a configuration the case makes slow on the host,
# so a desk restart or a cut transport can meet the package step (A13,
# A14).
if [ "$1" = configure ] && [ -s /etc/udpi-slow-postinst ]; then
  sleep "$(cat /etc/udpi-slow-postinst)"
fi
if [ "$1" = configure ] && [ -d /run/systemd/system ]; then
  systemctl daemon-reload || true
  if [ -z "$2" ]; then
    systemctl enable "PKG.service" >/dev/null 2>&1 || true
    systemctl start "PKG.service" || true
  fi
fi
POST
  sed -i "s/PKG/$name/" "$root/DEBIAN/postinst"
  chmod 755 "$root/DEBIAN/postinst"
  dpkg-deb --root-owner-group -b "$root" "$repo/pool/${name}_${version}_all.deb" >/dev/null
}

deb udpi-demo-a 1.0-1 ok
deb udpi-demo-a 1.1-1 ok
deb udpi-demo-a 1.2-1 fails
deb udpi-demo-b 1.0-1 ok
deb udpi-demo-b 1.1-1 ok
deb udpi-demo-c 1.0-1 ok
deb udpi-demo-c 1.1-1 ok
# PLAN Task 33 Batch 2: newer good versions, for the cases after A7.
deb udpi-demo-a 1.3-1 ok
deb udpi-demo-b 1.2-1 ok
deb udpi-demo-c 1.2-1 ok
deb udpi-demo-a 1.4-1 ok
deb udpi-demo-b 1.3-1 ok
deb udpi-demo-c 1.3-1 ok
# Review P328: a pre-dependency chain, so one upgrade is several dpkg calls.
deb udpi-demo-pre 1.0-1 ok
deb udpi-demo-pre 1.1-1 ok
deb udpi-demo-d 1.0-1 ok "udpi-demo-pre (>= 1.0-1)"
deb udpi-demo-d 1.1-1 ok "udpi-demo-pre (>= 1.1-1)"

plain() {
  local name=$1 version=$2 extra=${3:-} root="$work/build/$1_$2"
  mkdir -p "$root/DEBIAN" "$root/usr/share/$name"
  printf 'Package: %s\nVersion: %s\nArchitecture: all\nMaintainer: synthetic <test@example.invalid>\n%bDescription: synthetic system package for the update desk\n' \
    "$name" "$version" "$extra" > "$root/DEBIAN/control"
  echo "$version" > "$root/usr/share/$name/VERSION"
  dpkg-deb --root-owner-group -b "$root" "$repo/pool/${name}_${version}_all.deb" >/dev/null
}
for v in 1.0 1.1; do
  plain udpi-sys-base "$v"
  plain udpi-sys-lib "$v"
  plain udpi-sys-old "$v"
done
plain udpi-sys-app 1.0 'Depends: udpi-sys-lib (>= 1.0)\n'
plain udpi-sys-app 1.1 'Depends: udpi-sys-lib (>= 1.1)\n'
plain udpi-sys-new 1.0
plain udpi-sys-new 1.1 'Breaks: udpi-sys-old\n'
plain udpi-sys-hold 1.0
plain udpi-sys-hold 1.1 'Depends: udpi-sys-missing\n'

# One suite: its directory, name, signed or not, and its packages' files.
suite() {
  local top=$1 name=$2 signed=$3
  shift 3
  local d="$top/dists/$name/main/binary-amd64"
  mkdir -p "$d" "$top/pool"
  for f in "$@"; do
    [ -e "$top/pool/$f" ] || cp "$repo/pool/$f" "$top/pool/$f"
  done
  (cd "$top" && apt-ftparchive packages pool | awk -v keep="$*" '
    BEGIN { n = split(keep, k, " "); for (i = 1; i <= n; i++) want["pool/" k[i]] = 1 }
    { buf = buf $0 "\n" }
    /^Filename: / { f = $2 }
    /^$/ { if (f in want) printf "%s", buf; buf = ""; f = "" }
    END { if (f in want) printf "%s", buf }') > "$d/Packages"
  (cd "$top" && apt-ftparchive \
    -o APT::FTPArchive::Release::Origin=demo-test \
    -o APT::FTPArchive::Release::Label=demo-test \
    -o APT::FTPArchive::Release::Suite="$name" \
    -o APT::FTPArchive::Release::Codename="$name" \
    -o APT::FTPArchive::Release::Components=main \
    -o APT::FTPArchive::Release::Architectures="amd64 all" \
    release "dists/$name") > "$work/Release"
  mv "$work/Release" "$top/dists/$name/Release"
  if [ "$signed" = signed ]; then
    gpg --batch --yes --clearsign -o "$top/dists/$name/InRelease" "$top/dists/$name/Release"
  fi
}

# Every suite keeps the 1.0-1 files too, so the wrapper's backup can
# fetch the installed version (`apt-get download`) when apt's cache lacks it.
old="udpi-demo-a_1.0-1_all.deb udpi-demo-b_1.0-1_all.deb udpi-demo-c_1.0-1_all.deb udpi-demo-pre_1.0-1_all.deb udpi-demo-d_1.0-1_all.deb"
suite "$repo" s1 signed $old udpi-demo-a_1.1-1_all.deb udpi-demo-b_1.1-1_all.deb udpi-demo-c_1.1-1_all.deb udpi-demo-pre_1.1-1_all.deb udpi-demo-d_1.1-1_all.deb
suite "$repo" s2 signed $old udpi-demo-a_1.2-1_all.deb udpi-demo-b_1.1-1_all.deb udpi-demo-c_1.1-1_all.deb
suite "$repo" s3 signed $old udpi-demo-c_1.1-1_all.deb
suite "$repo" s4 signed $old udpi-demo-a_1.3-1_all.deb udpi-demo-b_1.2-1_all.deb udpi-demo-c_1.2-1_all.deb
suite "$repo" s5 signed $old udpi-demo-a_1.4-1_all.deb udpi-demo-b_1.3-1_all.deb udpi-demo-c_1.3-1_all.deb
sys0="udpi-sys-base_1.0_all.deb udpi-sys-lib_1.0_all.deb udpi-sys-old_1.0_all.deb udpi-sys-app_1.0_all.deb udpi-sys-new_1.0_all.deb udpi-sys-hold_1.0_all.deb"
sys1="udpi-sys-base_1.1_all.deb udpi-sys-lib_1.1_all.deb udpi-sys-app_1.1_all.deb udpi-sys-new_1.1_all.deb udpi-sys-hold_1.1_all.deb"
suite "$repo" s6 signed $old $sys0 $sys1
suite "$work/unsigned" s1 unsigned udpi-demo-a_1.1-1_all.deb

gpg --export > "$work/udpi-demo.pgp"
mkdir -p "$out"
tar -C "$work" -czf "$out/udpi-repo.tar.gz" repo unsigned udpi-demo.pgp
echo "make-repo: wrote $out/udpi-repo.tar.gz"
