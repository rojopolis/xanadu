#!/bin/bash -e

python3 -m venv --system-site-packages /opt/xanadu/deck-venv
/opt/xanadu/deck-venv/bin/pip install -q --no-cache-dir streamdeck

# Always-discoverable Bluetooth speaker "Xanadu" (prototype: open pairing, no PIN).
conf=/etc/bluetooth/main.conf
set_opt() {  # set_opt <section> <key> <value>
	if grep -qE "^#?\s*$2\s*=" "$conf"; then
		sed -i -E "s|^#?\s*$2\s*=.*|$2 = $3|" "$conf"
	else
		sed -i "/^\[$1\]/a $2 = $3" "$conf"
	fi
}
set_opt General Name Xanadu
set_opt General Class 0x240414
set_opt General DiscoverableTimeout 0
set_opt General PairableTimeout 0
set_opt General AlwaysPairable true
set_opt Policy AutoEnable true
systemctl enable xanadu-bt-agent

# The audio stack and app run in xanadu's user manager, started at boot by lingering.
systemctl --global enable xanadu-airplay.service xanadu-scope.service xanadu-deck.service
install -d /var/lib/systemd/linger
touch /var/lib/systemd/linger/xanadu
install -d -o xanadu -g xanadu /home/xanadu/.local /home/xanadu/.local/state

# Boot splash, pre-converted to the framebuffer's format (1920x515 RGB565).
python3 - <<'PY'
import numpy as np
from PIL import Image
im = Image.open("/opt/xanadu/splash.png").convert("RGB")
a = np.asarray(im, dtype=np.uint16)
((a[..., 0] >> 3) << 11 | (a[..., 1] >> 2) << 5 | (a[..., 2] >> 3)).astype("<u2").tofile("/opt/xanadu/splash.rgb565")
PY
systemctl enable xanadu-splash
