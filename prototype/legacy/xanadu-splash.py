#!/usr/bin/python3
"""Boot splash: the scope's LOADING frame on the console framebuffer, with its progress
bar filling until the scope takes over the display.

There is no real progress to report, so the bar is paced by how long the previous boot
took to bring the scope up (kept on the data partition), easing off near the end rather
than stopping if this boot is slower.
"""
import json
import os
import time

SPLASH = "/opt/xanadu/splash.rgb565"          # frame with an empty bar
BAR = "/opt/xanadu/splash-bar.rgb565"         # the filled bar's region, row by row
BAR_BOX = "/opt/xanadu/splash-bar.json"       # {"x0", "y0", "x1", "y1"} of that region
READY = "/tmp/xanadu-scope-ready"             # touched by the scope once it owns the display
LAST = "/data/xanadu/boot-seconds"            # how long the last boot took to get there
FB = "/sys/class/graphics/fb0"
W, H = 1920, 515
DEFAULT_BOOT = 15.0


def boottime():
    return time.clock_gettime(time.CLOCK_BOOTTIME)


def read(path):
    try:
        with open(path) as f:
            return f.read().strip()
    except OSError:
        return None


def last_boot():
    try:
        return max(5.0, min(120.0, float(read(LAST))))
    except (TypeError, ValueError):
        return None


def progress(t, expected):
    if t < expected * 0.95:
        return t / expected
    return 0.95 + 0.05 * (1 - 0.5 ** ((t - expected * 0.95) / expected))


def main():
    for _ in range(50):
        if os.access("/dev/fb0", os.W_OK):
            break
        time.sleep(0.1)
    if read(f"{FB}/virtual_size") != f"{W},{H}" or read(f"{FB}/bits_per_pixel") != "16":
        return
    with open(SPLASH, "rb") as f:
        frame = f.read()
    with open(BAR_BOX) as f:
        box = json.load(f)
    with open(BAR, "rb") as f:
        bar = f.read()
    x0, y0, x1, y1 = box["x0"], box["y0"], box["x1"], box["y1"]
    bw = x1 - x0

    fb = os.open("/dev/fb0", os.O_WRONLY)
    os.pwrite(fb, frame, 0)

    expected, shown = last_boot(), 0
    while not os.path.exists(READY):
        if expected is None:
            expected = last_boot()            # /data is mounted partway through boot
        cols = round(bw * progress(boottime(), expected or DEFAULT_BOOT))
        if cols > shown:
            for y in range(y0, y1):
                row = (y - y0) * bw * 2
                os.pwrite(fb, bar[row + shown * 2:row + cols * 2], (y * W + x0 + shown) * 2)
            shown = cols
        time.sleep(0.05)
    os.close(fb)

    if os.path.ismount("/data"):
        os.makedirs(os.path.dirname(LAST), exist_ok=True)
        with open(LAST + ".tmp", "w") as f:
            f.write(f"{boottime():.1f}\n")
        os.replace(LAST + ".tmp", LAST)


if __name__ == "__main__":
    main()
