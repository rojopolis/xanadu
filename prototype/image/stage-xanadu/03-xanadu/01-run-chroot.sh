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

# Boot splash, pre-converted to the framebuffer's format (1920x515 RGB565): the LOADING
# frame with an empty bar, plus the region where the full-bar frame clearly differs from
# it (ignoring film grain, padded for the bloom), which xanadu-splash reveals left to right.
python3 - <<'PY'
import json
import numpy as np
from PIL import Image

def load(path):
    return np.asarray(Image.open(path).convert("RGB"), dtype=np.int16)

def rgb565(a):
    a = a.astype(np.uint16)
    return ((a[..., 0] >> 3) << 11 | (a[..., 1] >> 2) << 5 | (a[..., 2] >> 3)).astype("<u2")

empty, full = load("/opt/xanadu/splash.png"), load("/opt/xanadu/splash-full.png")
ys, xs = np.nonzero(np.abs(full - empty).max(axis=2) > 24)
pad = 12
box = dict(x0=int(xs.min()) - pad, y0=int(ys.min()) - pad, x1=int(xs.max()) + 1 + pad, y1=int(ys.max()) + 1 + pad)
empty, full = rgb565(empty), rgb565(full)
empty.tofile("/opt/xanadu/splash.rgb565")
full[box["y0"]:box["y1"], box["x0"]:box["x1"]].tofile("/opt/xanadu/splash-bar.rgb565")
with open("/opt/xanadu/splash-bar.json", "w") as f:
    json.dump(box, f)
PY
systemctl enable xanadu-splash
