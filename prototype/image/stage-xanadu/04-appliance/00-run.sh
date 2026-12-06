#!/bin/bash -e
# Appliance boot: no console on the display, no first-boot resize, HDMI audio off,
# state bound in from the data partition.

boot="${ROOTFS_DIR}/boot/firmware"
sed -i -E 's/ ?console=tty1//; s/ ?resize//' "$boot/cmdline.txt"
sed -i -E 's/$/ quiet loglevel=3 logo.nologo vt.global_cursor_default=0 consoleblank=0 video=HDMI-A-1:panel_orientation=upside_down/' \
	"$boot/cmdline.txt"

sed -i -E 's/^dtoverlay=vc4-kms-v3d$/dtoverlay=vc4-kms-v3d,noaudio/; s/^dtparam=audio=on/dtparam=audio=off/' "$boot/config.txt"
grep -q '^disable_splash=' "$boot/config.txt" || echo 'disable_splash=1' >> "$boot/config.txt"

echo 'LABEL=XANADUDATA  /data  ext4  defaults,noatime,nofail,x-systemd.device-timeout=5s  0  2' \
	>> "${ROOTFS_DIR}/etc/fstab"
install -d "${ROOTFS_DIR}/data"
install -m 755 files/xanadu-persist "${ROOTFS_DIR}/usr/local/sbin/"
install -m 644 files/xanadu-persist.service "${ROOTFS_DIR}/etc/systemd/system/"
install -D -m 755 files/xanadu-ssh "${ROOTFS_DIR}/usr/local/lib/xanadu/xanadu-ssh"
install -m 644 files/xanadu-ssh.service "${ROOTFS_DIR}/etc/systemd/system/"
install -m 644 files/20-xanadu.conf "${ROOTFS_DIR}/etc/ssh/sshd_config.d/"
install -m 755 files/overlay "${ROOTFS_DIR}/etc/initramfs-tools/scripts/overlay"
install -m 644 files/xanadu-captive.conf "${ROOTFS_DIR}/etc/NetworkManager/dnsmasq-shared.d/"
