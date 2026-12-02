#!/bin/bash -e
# AAC codec for Bluetooth A2DP. Debian builds PipeWire without it (fdk-aac is non-free),
# so build just that plugin from the source of the PipeWire version installed here.

apt-get install -y --no-install-recommends meson ninja-build git pkg-config build-essential \
	libfdk-aac-dev libbluetooth-dev libsbc-dev libdbus-1-dev libglib2.0-dev

ver=$(dpkg-query -W -f='${Version}' libspa-0.2-bluetooth | sed -E 's/^[0-9]+://; s/[-+~].*//')
src=/tmp/pipewire-src
rm -rf "$src"
git clone -q --depth 1 -b "$ver" https://gitlab.freedesktop.org/pipewire/pipewire.git "$src"
cd "$src"
meson setup build -Dauto_features=disabled -Dspa-plugins=enabled -Dbluez5=enabled -Ddbus=enabled \
	-Dbluez5-codec-aac=enabled '-Dsession-managers=[]' -Dexamples=disabled -Dtests=disabled \
	-Dman=disabled -Ddocs=disabled
ninja -C build spa/plugins/bluez5/libspa-codec-bluez5-aac.so
install -m 644 build/spa/plugins/bluez5/libspa-codec-bluez5-aac.so \
	"/usr/lib/$(dpkg-architecture -qDEB_HOST_MULTIARCH)/spa-0.2/bluez5/"
rm -rf "$src"
