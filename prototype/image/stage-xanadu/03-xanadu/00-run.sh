#!/bin/bash -e
# Xanadu app: scope, Stream Deck, knob and AirPlay config, run as user services of the
# lingering "xanadu" user (no desktop session).

install -d "${ROOTFS_DIR}/opt/xanadu/app"
install -m 644 files/app/* "${ROOTFS_DIR}/opt/xanadu/app/"
chmod 755 "${ROOTFS_DIR}"/opt/xanadu/app/xanadu-{scope,deck,knob}
install -m 644 files/xanadu-airplay.service files/xanadu-scope.service files/xanadu-deck.service files/xanadu-knob.service \
	"${ROOTFS_DIR}/etc/systemd/user/"
install -m 644 files/xanadu-bt-agent.service "${ROOTFS_DIR}/etc/systemd/system/"
install -D -m 644 files/50-xanadu.conf "${ROOTFS_DIR}/etc/wireplumber/wireplumber.conf.d/50-xanadu.conf"
install -m 644 files/60-streamdeck.rules "${ROOTFS_DIR}/etc/udev/rules.d/"
# The knob's firmware, flashed onto it whenever it reports a different version.
install -D -m 644 files/knob/xanadu-knob.uf2 files/knob/xanadu-knob.version -t "${ROOTFS_DIR}/opt/xanadu/knob/"
install -D -m 755 files/knob-flash "${ROOTFS_DIR}/usr/local/lib/xanadu/knob-flash"
install -m 644 files/xanadu-knob-update.service "${ROOTFS_DIR}/etc/systemd/system/"
install -m 644 files/61-xanadu-knob.rules "${ROOTFS_DIR}/etc/udev/rules.d/"
install -m 644 files/splash.png files/splash-full.png "${ROOTFS_DIR}/opt/xanadu/"
install -D -m 755 files/xanadu-splash "${ROOTFS_DIR}/usr/local/lib/xanadu/xanadu-splash"
install -m 644 files/xanadu-splash.service "${ROOTFS_DIR}/etc/systemd/system/"
# Wi-Fi setup: a hotspot and setup page when offline, and the NETWORK menu's backend.
install -D -m 755 files/xanadu-wifi "${ROOTFS_DIR}/usr/local/lib/xanadu/xanadu-wifi"
install -m 644 files/xanadu-wifi.service "${ROOTFS_DIR}/etc/systemd/system/"
