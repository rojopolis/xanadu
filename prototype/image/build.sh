#!/usr/bin/env bash
# Build the Xanadu appliance with pi-gen (Raspberry Pi OS Lite, trixie, arm64): an A/B SD-card
# image (16 GB card or larger) plus a signed RAUC bundle for over-the-air updates.
# Run on an arm64 Debian/Ubuntu host with sudo and Docker (the Rust programs are compiled in containers):
#     prototype/image/build.sh
#
# Settings (environment):
#   VERSION             semantic version baked into the image and bundle (CI passes the tag,
#                       v1.2.3 -> 1.2.3). Local builds default to 0.0.0-dev.<timestamp>, which
#                       every real release supersedes.
#   XANADU_UPDATE_REPO  GitHub owner/repo whose releases the appliance updates from
#                       (default rojopolis/xanadu; empty disables update checks)
#   RESUME=1            reuse the previous build's base stages (0-2), rerun only the xanadu stage
#   WORK                build directory (default ~/image/work)
#
# Secrets (prototype/image/secrets/, gitignored):
#   authorized_keys     optional SSH public keys baked in for the "xanadu" user. Without them
#                       SSH stays off unless the SD card's AUTOBOOT partition (FAT, writable
#                       from any computer) carries an authorized_keys file at boot.
#   rauc/key.pem, rauc/cert.pem
#                       update signing key and certificate, created on the first build.
#                       Devices only accept bundles signed by the cert baked into them, so
#                       keep these: losing them means reflashing every card.
#
# Networking: Ethernet (DHCP), or Wi-Fi set up on the device itself. With neither, xanadu-wifi
# opens a setup hotspot (name, password and QR code on the screen) with a page for choosing a
# network; the knob's NETWORK menu can join one too. No network is baked into the image.
# Output: $WORK/deploy/xanadu-<version>.img.xz and xanadu-<version>.raucb
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PROTO="$(dirname "$HERE")"
WORK="${WORK:-$HOME/image/work}"
PIGEN_REF=ac7da68984dee90bee0e581a3dd2af067ec824bd    # pi-gen arm64 branch, 2026-11-30
VERSION="${VERSION:-0.0.0-dev.$(date -u +%Y%m%d%H%M)}"
REPO="${XANADU_UPDATE_REPO-rojopolis/xanadu}"

keys="$HERE/secrets/authorized_keys"
if [ -s "$keys" ]; then ssh=1; else ssh=0; keys=/dev/null; fi

signing="$HERE/secrets/rauc"
if [ ! -f "$signing/key.pem" ]; then
  mkdir -p "$signing" && chmod 700 "$signing"
  openssl req -x509 -newkey rsa:4096 -nodes -days 36500 -subj "/CN=Xanadu update signing" \
    -keyout "$signing/key.pem" -out "$signing/cert.pem" 2>/dev/null
  echo "created update signing key in $signing (back it up)"
fi

# pi-gen's dependencies plus the A/B image and bundle tools.
sudo apt-get update -q >/dev/null
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q quilt parted qemu-user-binfmt debootstrap \
  zerofree zip dosfstools e2fsprogs libcap2-bin rsync xz-utils curl xxd file git kmod bc gpg pigz \
  arch-test debian-archive-keyring rauc squashfs-tools gdisk >/dev/null

mkdir -p "$WORK"
cd "$WORK"
if [ "${RESUME:-0}" = 1 ] && [ -d pi-gen/work ]; then
  touch pi-gen/stage0/SKIP pi-gen/stage1/SKIP pi-gen/stage2/SKIP
  sudo rm -rf pi-gen/stage-xanadu pi-gen/work/xanadu/stage-xanadu pi-gen/deploy
else
  [ -d pi-gen ] && sudo rm -rf pi-gen
  git clone -q -b arm64 https://github.com/RPi-Distro/pi-gen.git
  git -C pi-gen checkout -q "$PIGEN_REF"
  rm pi-gen/stage2/EXPORT_IMAGE        # only the xanadu stage produces an image
fi

cp -r "$HERE/stage-xanadu" pi-gen/
files=pi-gen/stage-xanadu/03-xanadu/files
mkdir -p "$files/app"
"$PROTO/scope-rs/build.sh"                  # the scope is Rust, built in a trixie container,
"$PROTO/controls-rs/build.sh"               # as are the controls, updater and boot splash,
"$PROTO/knob-fw/build.sh"                   # and the knob's Pico 2 firmware
install -D -m 644 "$PROTO/knob-fw/out/xanadu-knob.uf2" "$files/knob/xanadu-knob.uf2"
install -m 644 "$PROTO/knob-fw/out/xanadu-knob.version" "$files/knob/"
cp "$PROTO/knob-fw/flash.sh" "$files/knob-flash"
cp "$PROTO/scope-rs/out/xanadu-scope" "$PROTO/controls-rs/out/xanadu-deck" "$PROTO/controls-rs/out/xanadu-knob" \
  "$PROTO/airplay/shairport-sync.conf" "$files/app/"
cp "$PROTO/controls-rs/out/xanadu-splash" "$PROTO/controls-rs/out/xanadu-wifi" "$files/"
cp "$PROTO/controls-rs/out/xanadu-update" pi-gen/stage-xanadu/05-ota/files/
cp "$signing/cert.pem" pi-gen/stage-xanadu/05-ota/files/keyring.pem

cat > pi-gen/config <<EOF
IMG_NAME=xanadu
RELEASE=trixie
DEPLOY_COMPRESSION=none
TARGET_HOSTNAME=xanadu
FIRST_USER_NAME=xanadu
FIRST_USER_PASS=$(openssl rand -hex 24)
DISABLE_FIRST_BOOT_USER_RENAME=1
ENABLE_SSH=$ssh
PUBKEY_ONLY_SSH=$ssh
PUBKEY_SSH_FIRST_USER="$(cat "$keys")"
PASSWORDLESS_SUDO=1
ENABLE_CLOUD_INIT=0
LOCALE_DEFAULT=en_US.UTF-8
KEYBOARD_KEYMAP=us
KEYBOARD_LAYOUT="English (US)"
TIMEZONE_DEFAULT=America/Los_Angeles
WPA_COUNTRY=US
STAGE_LIST="stage0 stage1 stage2 stage-xanadu"
export XANADU_VERSION="$VERSION"
export XANADU_UPDATE_REPO="$REPO"
EOF

cd pi-gen
sudo nice -n 19 ionice -c3 ./build.sh -c config

img=$(ls -t deploy/*xanadu*.img | head -1)
sudo "$HERE/finish-image.sh" "$img" "$WORK/deploy" "$VERSION" "$signing/key.pem" "$signing/cert.pem"
sudo chown -R "$(id -u):$(id -g)" "$WORK/deploy"
xz -T0 -f "$WORK/deploy/xanadu-$VERSION.img"
echo "built $WORK/deploy/xanadu-$VERSION.img.xz"
echo "built $WORK/deploy/xanadu-$VERSION.raucb"
