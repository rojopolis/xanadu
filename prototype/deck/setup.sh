#!/usr/bin/env bash
# One-time setup for the Stream Deck controller: USB access rule and Python venv.
# Run on the Pi with sudo.
set -euo pipefail

DEBIAN_FRONTEND=noninteractive apt-get install -y -q libhidapi-libusb0 python3-pil python3-dbus python3-venv fonts-dejavu-core >/dev/null

# Elgato devices: let the desktop user open them (the library talks to them via libusb).
cat > /etc/udev/rules.d/60-streamdeck.rules <<'RULES'
SUBSYSTEMS=="usb", ATTRS{idVendor}=="0fd9", GROUP="plugdev", MODE="0660", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="0fd9", GROUP="plugdev", MODE="0660", TAG+="uaccess"
RULES
udevadm control --reload-rules
udevadm trigger --attr-match=idVendor=0fd9

# System site-packages for dbus and PIL from apt.
python3 -m venv --system-site-packages /opt/xanadu/deck-venv
/opt/xanadu/deck-venv/bin/pip install -q streamdeck
