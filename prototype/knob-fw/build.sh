#!/bin/sh -e
# Build the knob firmware: out/xanadu-knob.uf2, to copy onto the Pico 2's RP2350 drive
# (hold BOOTSEL while plugging it in).
cd "$(dirname "$0")"
docker build -q -t xanadu-knob-fw -f Dockerfile.build . >/dev/null
docker run --rm -v "$PWD":/src -w /src -v xanadu-knob-cargo:/usr/local/cargo/registry -v xanadu-knob-target:/src/target \
	xanadu-knob-fw sh -ec '
		cargo build --release
		mkdir -p out
		cp target/thumbv8m.main-none-eabihf/release/xanadu-knob out/xanadu-knob.elf
		picotool uf2 convert out/xanadu-knob.elf out/xanadu-knob.uf2 --family rp2350-arm-s
		ls -l out/xanadu-knob.uf2'
# The version the firmware reports (bcdDevice, 4 hex digits), for knob-flash --if-outdated.
sed -n 's/^pub const FIRMWARE: u16 = 0x\([0-9A-Fa-f]\{4\}\);.*/\1/p' src/main.rs | tr A-F a-f > out/xanadu-knob.version
[ -s out/xanadu-knob.version ] || { echo "no FIRMWARE version in src/main.rs" >&2; exit 1; }
