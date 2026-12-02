#!/bin/bash -e
# AirPlay 2 receiver: nqptp + shairport-sync built from source (Debian's package lacks AirPlay 2).
# Build dependencies are removed again in 04-appliance.

apt-get install -y --no-install-recommends build-essential git autoconf automake libtool pkg-config \
	libpopt-dev libconfig-dev libasound2-dev libavahi-client-dev libssl-dev libsoxr-dev libplist-dev \
	libsodium-dev libplist-utils libavutil-dev libavcodec-dev libavformat-dev uuid-dev libgcrypt20-dev xxd \
	libpipewire-0.3-dev libglib2.0-dev libpulse-dev

src=/tmp/xanadu-src
rm -rf "$src" && mkdir -p "$src" && cd "$src"

git clone -q --depth 1 -b 1.2.9 https://github.com/mikebrady/nqptp.git
(cd nqptp && autoreconf -fi && ./configure --with-systemd-startup && make -j"$(nproc)" && make install)

git clone -q --depth 1 -b 5.6.3 https://github.com/mikebrady/shairport-sync.git
(cd shairport-sync && autoreconf -fi && ./configure --sysconfdir=/etc --with-alsa --with-pipewire \
	--with-pulseaudio --with-soxr --with-avahi --with-ssl=openssl --with-airplay-2 --with-metadata \
	--with-dbus-interface --with-mpris-interface && make -j"$(nproc)" && make install)

systemctl enable nqptp
rm -rf "$src"
