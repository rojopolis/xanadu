#!/bin/bash -e

# SSH host keys are made per device by xanadu-ssh, on the data partition; none ship in the image.
rm -f /etc/ssh/ssh_host_*
systemctl disable regenerate_ssh_host_keys sshswitch 2>/dev/null || true
systemctl enable xanadu-ssh
systemctl disable rpi-resize 2>/dev/null || true
[ -d /etc/cloud ] && touch /etc/cloud/cloud-init.disabled

systemctl mask getty@tty1                       # no login prompt over the scope
systemctl enable xanadu-persist
systemctl disable apt-daily.timer apt-daily-upgrade.timer man-db.timer 2>/dev/null || true

# Drop the build tools, keeping the shared libraries the hand-built binaries link against.
arch=$(dpkg-architecture -qDEB_HOST_MULTIARCH)
for f in /usr/local/bin/shairport-sync /usr/local/bin/nqptp /opt/xanadu/app/xanadu-scope \
	"/usr/lib/$arch/spa-0.2/bluez5/libspa-codec-bluez5-aac.so"; do
	ldd "$f" | awk '/=> \// {print $3}'
done | sort -u | xargs -r realpath | xargs -r dpkg -S 2>/dev/null | cut -d: -f1 | sort -u | xargs -r apt-mark manual
# Exactly what 01-airplay and 02-bt-aac installed, plus the compilers and kernel headers
# that come with the base image (a '*-dev' glob would also catch runtime dependencies).
apt-get purge -y build-essential git autoconf automake libtool pkg-config meson ninja-build xxd \
	libplist-utils libpopt-dev libconfig-dev libasound2-dev libavahi-client-dev libssl-dev libsoxr-dev \
	libplist-dev libsodium-dev libavutil-dev libavcodec-dev libavformat-dev uuid-dev libgcrypt20-dev \
	libpipewire-0.3-dev libglib2.0-dev libpulse-dev libfdk-aac-dev libbluetooth-dev libsbc-dev libdbus-1-dev \
	gcc gcc-14 cpp cpp-14 gcc-aarch64-linux-gnu gcc-14-aarch64-linux-gnu cpp-aarch64-linux-gnu \
	cpp-14-aarch64-linux-gnu libgcc-14-dev libc6-dev linux-libc-dev libcrypt-dev dpkg-dev manpages-dev make \
	binutils binutils-aarch64-linux-gnu linux-headers-rpi-2712 linux-headers-rpi-v8
apt-get autoremove --purge -y
apt-get clean
for f in /usr/local/bin/shairport-sync /usr/local/bin/nqptp /opt/xanadu/app/xanadu-scope \
	"/usr/lib/$arch/spa-0.2/bluez5/libspa-codec-bluez5-aac.so"; do
	if ldd "$f" | grep -q 'not found'; then echo "missing libraries for $f" >&2; ldd "$f" >&2; exit 1; fi
done
python3 -c 'import dbus, PIL, evdev' || { echo "missing app Python modules" >&2; exit 1; }
/opt/xanadu/deck-venv/bin/python -c 'import StreamDeck' || { echo "missing StreamDeck module" >&2; exit 1; }

# Read-only root: mount it under a RAM overlay from the initramfs (boot=overlay).
grep -qx overlay /etc/initramfs-tools/modules || echo overlay >> /etc/initramfs-tools/modules
update-initramfs -u -k all
sed -i 's/^/boot=overlay /' /boot/firmware/cmdline.txt
# The boot partition isn't mounted at all: each A/B slot has its own, and RAUC writes it whole.
sed -i -E '\#\s/boot/firmware\s#d' /etc/fstab
# Nor is root listed: it's an overlay set up by the initramfs, and its partition differs per slot.
sed -i -E '\#^\S+\s+/\s#d' /etc/fstab
