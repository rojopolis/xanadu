#!/bin/bash -e
# Over-the-air updates: RAUC with the Pi 5 firmware's tryboot A/B switch (autoboot.txt).
# Slots: bootA/rootA and bootB/rootB GPT partitions, laid out by finish-image.sh.

install -D -m 644 files/system.conf "${ROOTFS_DIR}/etc/rauc/system.conf"
install -m 644 files/keyring.pem "${ROOTFS_DIR}/etc/rauc/keyring.pem"
install -d "${ROOTFS_DIR}/usr/local/lib/xanadu" "${ROOTFS_DIR}/etc/xanadu"
install -m 755 files/rauc-tryboot files/rauc-post-install files/xanadu-update files/xanadu-health \
	"${ROOTFS_DIR}/usr/local/lib/xanadu/"
install -m 644 files/xanadu-update.service files/xanadu-update.timer files/xanadu-health.service \
	"${ROOTFS_DIR}/etc/systemd/system/"
install -D -m 644 files/watchdog.conf "${ROOTFS_DIR}/etc/systemd/system.conf.d/watchdog.conf"
printf 'REPO=%s\n' "${XANADU_UPDATE_REPO}" > "${ROOTFS_DIR}/etc/xanadu/update.conf"
printf 'VERSION=%s\n' "${XANADU_VERSION}" > "${ROOTFS_DIR}/etc/xanadu-release"
