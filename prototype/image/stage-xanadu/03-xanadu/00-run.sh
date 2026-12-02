#!/bin/bash -e
# Xanadu app: scope, Stream Deck and AirPlay config, run as user services of the
# lingering "xanadu" user (no desktop session).

install -d "${ROOTFS_DIR}/opt/xanadu/app"
install -m 644 files/app/* "${ROOTFS_DIR}/opt/xanadu/app/"
install -m 644 files/xanadu-airplay.service files/xanadu-scope.service files/xanadu-deck.service \
	"${ROOTFS_DIR}/etc/systemd/user/"
install -m 644 files/xanadu-bt-agent.service "${ROOTFS_DIR}/etc/systemd/system/"
install -D -m 644 files/50-xanadu.conf "${ROOTFS_DIR}/etc/wireplumber/wireplumber.conf.d/50-xanadu.conf"
install -m 644 files/60-streamdeck.rules "${ROOTFS_DIR}/etc/udev/rules.d/"
