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
systemctl --global enable xanadu-airplay.service xanadu-scope.service xanadu-deck.service xanadu-knob.service
install -d /var/lib/systemd/linger
touch /var/lib/systemd/linger/xanadu
install -d -o xanadu -g xanadu /home/xanadu/.local /home/xanadu/.local/state

# Boot splash, pre-converted to the framebuffer's format (1920x515 RGB565): the LOADING
# frame with an empty bar, plus the region where the full-bar frame clearly differs from
# it (ignoring film grain, padded for the bloom), which xanadu-splash reveals left to right.
python3 - <<'PY'
import json
from PIL import Image, ImageChops

def rgb565(im):
    """Little-endian RGB565 bytes."""
    r, g, b = im.split()
    hi = ImageChops.add(r.point(lambda v: v & 0xF8), g.point(lambda v: v >> 5))
    lo = ImageChops.add(g.point(lambda v: (v << 3) & 0xE0), b.point(lambda v: v >> 3))
    return Image.merge("LA", (lo, hi)).tobytes()

empty = Image.open("/opt/xanadu/splash.png").convert("RGB")
full = Image.open("/opt/xanadu/splash-full.png").convert("RGB")
diff = ImageChops.difference(full, empty).split()
changed = ImageChops.lighter(ImageChops.lighter(diff[0], diff[1]), diff[2]).point(lambda v: 255 if v > 24 else 0)
x0, y0, x1, y1 = changed.getbbox()
pad = 12
box = dict(x0=x0 - pad, y0=y0 - pad, x1=x1 + pad, y1=y1 + pad)
with open("/opt/xanadu/splash.rgb565", "wb") as f:
    f.write(rgb565(empty))
with open("/opt/xanadu/splash-bar.rgb565", "wb") as f:
    f.write(rgb565(full.crop((box["x0"], box["y0"], box["x1"], box["y1"]))))
with open("/opt/xanadu/splash-bar.json", "w") as f:
    json.dump(box, f)
PY
systemctl enable xanadu-splash
