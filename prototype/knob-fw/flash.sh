#!/bin/sh -e
# Flash the knob firmware from the Pi it's plugged into (installed there as knob-flash):
#     flash.sh [--if-outdated] xanadu-knob.uf2
# Asks the running firmware to reboot into the USB bootloader (HID command 0xB0), or uses
# a Pico already in the bootloader (held BOOTSEL while plugging in), then copies the UF2.
# --if-outdated: only if the knob reports a different version (its USB bcdDevice) from the
# one in xanadu-knob.version beside the UF2, and at most once per boot.
SUDO=$([ "$(id -u)" = 0 ] || echo sudo)
outdated=0
[ "$1" = --if-outdated ] && { outdated=1; shift; }
uf2=${1:?usage: flash.sh [--if-outdated] firmware.uf2}
drive=/dev/disk/by-label/RP2350

knob_usb() {  # sysfs dir of the knob (pid.codes 1209:0001, "Xanadu Knob")
	for d in /sys/bus/usb/devices/*; do
		[ "$(cat "$d/idVendor" 2>/dev/null):$(cat "$d/idProduct" 2>/dev/null)" = 1209:0001 ] &&
			grep -qs 'Xanadu Knob' "$d/product" && { echo "$d"; return; }
	done
}

if [ "$outdated" = 1 ]; then
	want=$(cat "${uf2%.uf2}.version" 2>/dev/null) || { echo "no ${uf2%.uf2}.version" >&2; exit 1; }
	dev=$(knob_usb)
	[ -n "$dev" ] || exit 0                       # no knob plugged in
	have=$(cat "$dev/bcdDevice")
	[ "$have" = "$want" ] && exit 0
	marker=/run/xanadu-knob-flash-$want
	[ -e "$marker" ] && { echo "already tried flashing $want this boot" >&2; exit 0; }
	$SUDO touch "$marker"
	echo "knob firmware $have -> $want"
fi

if [ ! -e "$drive" ]; then
	hid=$(grep -l 'Xanadu Knob' /sys/class/hidraw/*/device/uevent 2>/dev/null | head -1 | cut -d/ -f5)
	[ -n "$hid" ] || { echo "no Xanadu Knob and no RP2350 drive: hold BOOTSEL while plugging the Pico in" >&2; exit 1; }
	# report number 0 (the device uses none), then 0xB0: reboot into the bootloader
	printf '\000\260' | $SUDO tee "/dev/$hid" >/dev/null
	for _ in $(seq 40); do [ -e "$drive" ] && break; sleep 0.25; done
	[ -e "$drive" ] || { echo "the knob didn't come back as the RP2350 drive" >&2; exit 1; }
fi
mnt=$(mktemp -d)
$SUDO mount "$drive" "$mnt"
$SUDO cp "$uf2" "$mnt/"
sync
$SUDO umount "$mnt" 2>/dev/null || true   # the Pico reboots as soon as the copy lands
rmdir "$mnt"
for _ in $(seq 40); do [ -n "$(knob_usb)" ] && break; sleep 0.25; done
if [ -n "$(knob_usb)" ]; then echo "flashed: the knob is back (firmware $(cat "$(knob_usb)/bcdDevice"))"; else echo "copied; the knob hasn't reappeared yet" >&2; fi
