#!/bin/bash -e
# Appliance boot: no console on the display, no first-boot resize, HDMI audio off,
# state bound in from the data partition.

boot="${ROOTFS_DIR}/boot/firmware"
sed -i -E 's/ ?console=tty1//; s/ ?resize//' "$boot/cmdline.txt"
sed -i -E 's/$/ quiet loglevel=3 logo.nologo vt.global_cursor_default=0 consoleblank=0 video=HDMI-A-1:panel_orientation=upside_down/' \
	"$boot/cmdline.txt"

sed -i -E 's/^dtoverlay=vc4-kms-v3d$/dtoverlay=vc4-kms-v3d,noaudio/; s/^dtparam=audio=on/dtparam=audio=off/' "$boot/config.txt"
grep -q '^disable_splash=' "$boot/config.txt" || echo 'disable_splash=1' >> "$boot/config.txt"
# The knob: a quadrature encoder on GPIO17/27 (one state change per detent, hence 4 steps
# per period) and its push switch on GPIO22, as kernel input devices (see knob.py). The
# encoder pins get pull-downs so they don't float (and "turn") with no encoder fitted.
grep -q '^dtoverlay=rotary-encoder' "$boot/config.txt" || cat >> "$boot/config.txt" <<'TXT'
gpio=17,27=ip,pd
dtoverlay=rotary-encoder,pin_a=17,pin_b=27,relative_axis=1,steps-per-period=4
dtoverlay=gpio-key,gpio=22,active_low=1,gpio_pull=up,keycode=28,label=knob
TXT

echo 'LABEL=XANADUDATA  /data  ext4  defaults,noatime,nofail,x-systemd.device-timeout=5s  0  2' \
	>> "${ROOTFS_DIR}/etc/fstab"
install -d "${ROOTFS_DIR}/data"
install -m 755 files/xanadu-persist "${ROOTFS_DIR}/usr/local/sbin/"
install -m 644 files/xanadu-persist.service "${ROOTFS_DIR}/etc/systemd/system/"
install -D -m 755 files/xanadu-ssh "${ROOTFS_DIR}/usr/local/lib/xanadu/xanadu-ssh"
install -m 644 files/xanadu-ssh.service "${ROOTFS_DIR}/etc/systemd/system/"
install -m 644 files/20-xanadu.conf "${ROOTFS_DIR}/etc/ssh/sshd_config.d/"
install -m 755 files/overlay "${ROOTFS_DIR}/etc/initramfs-tools/scripts/overlay"
