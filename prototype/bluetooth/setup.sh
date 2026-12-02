#!/usr/bin/env bash
# Configure the Pi as an always-discoverable Bluetooth (A2DP) speaker named "Xanadu".
# Audio is received by PipeWire in the desktop session, so the scope sees it too.
# Run on the Pi with sudo. Prototype only: pairing is open, no PIN.
set -euo pipefail

DEBIAN_FRONTEND=noninteractive apt-get install -y -q bluez-tools >/dev/null

conf=/etc/bluetooth/main.conf
cp --update=none "$conf" "$conf.orig"
set_opt() {  # set_opt <section> <key> <value>
  if grep -qE "^#?\s*$2\s*=" "$conf"; then
    sed -i -E "s|^#?\s*$2\s*=.*|$2 = $3|" "$conf"
  else
    sed -i "/^\[$1\]/a $2 = $3" "$conf"
  fi
}
set_opt General Name Xanadu
set_opt General Class 0x240414          # audio / loudspeaker
set_opt General DiscoverableTimeout 0
set_opt General PairableTimeout 0
set_opt General AlwaysPairable true
set_opt Policy AutoEnable true

install -m 644 "$(dirname "$0")/xanadu-bt-agent.service" /etc/systemd/system/
systemctl daemon-reload
systemctl restart bluetooth
systemctl enable --now xanadu-bt-agent.service
