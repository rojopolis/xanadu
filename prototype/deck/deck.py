#!/usr/bin/env python3
"""Stream Deck controls for the Xanadu prototype.

A 3 x 3 block of keys shows the album art as one picture (with no cover, the XANADU logo
across its middle row, as on the scope); the remaining keys drive
whichever source is active: AirPlay (shairport-sync's MPRIS/D-Bus interfaces on the
session bus) or Bluetooth (BlueZ's AVRCP player on the system bus). Keys are only
redrawn when what they show changes. Volume goes to the source device itself, so the
phone's slider stays in sync; with no source connected the volume keys do nothing, so
the Pi's own output stays at 0 dB.

The scope key cycles the scope's side tubes through waveform, spectrum, X-Y and VU; the
choice is kept in ~/.local/state, which survives reboots on the appliance.

Layout (15-key Stream Deck, 5 x 3):

    [ art ][ art ][ art ][ vol - ][ vol + ]
    [ art ][ art ][ art ][ prev  ][ next  ]
    [ art ][ art ][ art ][ play  ][ scope ]
"""

import json
import math
import os
import time

import dbus
from PIL import Image, ImageDraw, ImageFont, ImageOps
from StreamDeck.DeviceManager import DeviceManager
from StreamDeck.ImageHelpers import PILHelper
from StreamDeck.Transport.Transport import TransportError

from sources import AirPlay, Bluetooth, pick_source

REFRESH = 0.5              # seconds between state polls
ART_GAP = 25               # px of picture hidden behind the bezel between keys, so the art lines up

BG = (2, 8, 4)             # scope palette
FG = (64, 255, 112)        # the scope's default phosphor (P31 green); see scope_colours()
SETTINGS = os.path.expanduser("~/.local/state/xanadu/settings.json")  # the scope's, from the knob menu
PHOSPHORS = {"green": "40ff70", "amber": "ffb000", "white": "e6eeff", "blue": "4fa8ff"}  # as the scope
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
LOGO_FONT = "/usr/share/fonts/truetype/freefont/FreeMonoBold.ttf"   # the scope's logo face
LOGO = ["XA", "NA", "DU"]   # two letters per key across the art block's middle row
SCOPE_MODE = os.path.expanduser("~/.local/state/xanadu/scope-mode")   # read by xanadu-scope
SCOPE_MODES = ["waveform", "spectrum", "xy", "vu"]

COLS = 5
KEYS = {"vol_down": 3, "vol_up": 4, "prev": 8, "next": 9, "play": 13, "scope": 14}
ART_KEYS = [r * COLS + c for r in range(3) for c in range(3)]   # row-major, top left first


def font(size, face=FONT):
    try:
        return ImageFont.truetype(face, size)
    except OSError:
        return ImageFont.load_default(size)


# --- key images --------------------------------------------------------------

def blank(size):
    return Image.new("RGB", size, BG)


def draw_icon(size, kind, color=FG):
    img = blank(size)
    d = ImageDraw.Draw(img)
    w, h = size
    cx, cy, s = w / 2, h / 2, w * 0.2
    if kind == "play":
        d.polygon([(cx - s * 0.8, cy - s), (cx - s * 0.8, cy + s), (cx + s, cy)], fill=color)
    elif kind == "pause":
        d.rectangle([cx - s, cy - s, cx - s * 0.3, cy + s], fill=color)
        d.rectangle([cx + s * 0.3, cy - s, cx + s, cy + s], fill=color)
    elif kind in ("next", "prev"):
        d.polygon([(cx - s, cy - s), (cx - s, cy + s), (cx + s * 0.6, cy)], fill=color)
        d.rectangle([cx + s * 0.6, cy - s, cx + s, cy + s], fill=color)
        if kind == "prev":
            img = ImageOps.mirror(img)
    return img


def draw_text(size, big, small=None, color=FG):
    img = blank(size)
    d = ImageDraw.Draw(img)
    w, h = size
    d.text((w / 2, h / 2 - (6 if small else 0)), big, font=font(int(h * 0.36)), fill=color, anchor="mm")
    if small:
        d.text((w / 2, h - 6), small, font=font(int(h * 0.16)), fill=color, anchor="mb")
    return img


def scope_colours():
    """(bright, dim) key colours matching the scope's phosphor colour setting."""
    try:
        with open(SETTINGS) as f:
            name = json.load(f).get("colour", "green")
    except (OSError, ValueError, AttributeError):
        name = "green"
    hexa = PHOSPHORS.get(name, name if len(str(name)) == 6 else PHOSPHORS["green"])
    try:
        fg = tuple(int(hexa[i:i + 2], 16) for i in (0, 2, 4))
    except ValueError:
        fg = FG
    return fg, tuple(c * 2 // 5 for c in fg)


def draw_scope_mode(size, mode, color=FG):
    """A tiny trace of what the scope is showing, over the mode's name."""
    img = blank(size)
    d = ImageDraw.Draw(img)
    w, h = size
    x0, x1, y0, y1 = w * 0.14, w * 0.86, h * 0.14, h * 0.66
    cx, cy, rx, ry = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2
    n = 80
    if mode == "waveform":
        pts = [(x0 + (x1 - x0) * i / n, cy - ry * (0.7 * math.sin(i / n * 4 * math.pi)
                                                 + 0.25 * math.sin(i / n * 12 * math.pi))) for i in range(n + 1)]
        label = "WAVE"
    elif mode == "spectrum":
        def level(u):
            return 0.9 * math.exp(-((u - 0.25) / 0.08) ** 2) + 0.55 * math.exp(-((u - 0.5) / 0.05) ** 2) + 0.35 * (1 - u)
        pts = [(x0 + (x1 - x0) * i / n, y1 - (y1 - y0) * min(1.0, level(i / n))) for i in range(n + 1)]
        label = "SPECTRUM"
    elif mode == "xy":
        pts = [(cx + rx * 0.8 * math.sin(3 * t), cy - ry * 0.95 * math.sin(2 * t))
               for t in (i / n * 2 * math.pi for i in range(n + 1))]
        label = "X-Y"
    else:
        # a meter: scale arc and needle from a pivot below
        px, py, r = cx, y1 + ry * 0.4, ry * 1.5
        arc = [(px + r * math.sin(a), py - r * math.cos(a)) for a in (math.radians(-48 + 96 * i / n) for i in range(n + 1))]
        d.line(arc, fill=color, width=2, joint="curve")
        a = math.radians(20)
        pts = [(px + r * 0.3 * math.sin(a), py - r * 0.3 * math.cos(a)), (px + r * 1.05 * math.sin(a), py - r * 1.05 * math.cos(a))]
        label = "VU"
    d.line(pts, fill=color, width=2, joint="curve")
    d.text((w / 2, h - 6), label, font=font(int(h * 0.16)), fill=color, anchor="mb")
    return img


def scope_mode():
    try:
        with open(SCOPE_MODE) as f:
            mode = f.read().strip()
    except OSError:
        mode = None
    return mode if mode in SCOPE_MODES else SCOPE_MODES[0]


def next_scope_mode():
    mode = SCOPE_MODES[(SCOPE_MODES.index(scope_mode()) + 1) % len(SCOPE_MODES)]
    os.makedirs(os.path.dirname(SCOPE_MODE), exist_ok=True)
    tmp = SCOPE_MODE + ".tmp"
    with open(tmp, "w") as f:
        f.write(mode + "\n")
    os.replace(tmp, SCOPE_MODE)


def draw_logo(size, letters, color=FG):
    """Two letters of the logo, outlined like the scope's vector drawing of it."""
    img = blank(size)
    d = ImageDraw.Draw(img)
    w, h = size
    d.text((w / 2, h / 2), letters, font=font(int(h * 0.62), LOGO_FONT), anchor="mm",
           fill=BG, stroke_width=max(1, h // 36), stroke_fill=color)
    return img


def art_tiles(size, path):
    """Split the cover into 9 key images, skipping the strips hidden behind the bezels."""
    try:
        art = Image.open(path).convert("RGB")
    except (OSError, ValueError):
        return None
    w, h = size
    canvas = ImageOps.fit(art, (3 * w + 2 * ART_GAP, 3 * h + 2 * ART_GAP))
    return [canvas.crop((c * (w + ART_GAP), r * (h + ART_GAP), c * (w + ART_GAP) + w, r * (h + ART_GAP) + h))
            for r in range(3) for c in range(3)]


# --- controller --------------------------------------------------------------

class Controller:
    def __init__(self, deck):
        self.deck = deck
        self.size = deck.key_image_format()["size"]
        self.sources = [AirPlay(dbus.SessionBus()), Bluetooth(dbus.SystemBus())]
        self.current = self.sources[0]
        self.shown = {}            # key -> description of what's drawn there
        self.tiles = (None, None)  # (art path, tiles) for the current cover
        self.live = False          # a source is connected (volume keys go to it)

    def _pick_source(self):
        self.current, st = pick_source(self.sources, self.current)
        return self.current, st

    def on_key(self, deck, key, pressed):
        if not pressed:
            return
        action = {v: k for k, v in KEYS.items()}.get(key)
        try:
            if action in ("prev", "play", "next"):
                self.current.command({"prev": "Previous", "play": "PlayPause", "next": "Next"}[action])
            elif action in ("vol_down", "vol_up"):
                if self.live:              # no source: leave the Pi's output alone
                    self.current.change_volume(action == "vol_up")
            elif action == "scope":
                next_scope_mode()
        except dbus.DBusException as e:   # e.g. no AirPlay client connected
            print(f"{action}: {e.get_dbus_message()}", flush=True)
        self.refresh()

    def _set(self, key, desc, render):
        if self.shown.get(key) == desc:
            return
        img = render()
        with self.deck:
            self.deck.set_key_image(key, PILHelper.to_native_key_format(self.deck, img))
        self.shown[key] = desc

    def refresh(self):
        src, st = self._pick_source()
        status, art = st if st else ("stopped", None)
        live = st is not None and status != "stopped"
        self.live = live
        fg, dim = scope_colours()
        color = fg if live else dim
        size = self.size

        self._set(KEYS["prev"], ("prev", color), lambda: draw_icon(size, "prev", color))
        play_kind = "pause" if status == "playing" else "play"
        self._set(KEYS["play"], (play_kind, color), lambda: draw_icon(size, play_kind, color))
        self._set(KEYS["next"], ("next", color), lambda: draw_icon(size, "next", color))
        mode = scope_mode()
        self._set(KEYS["scope"], ("scope", mode, fg), lambda: draw_scope_mode(size, mode, fg))
        self._set(KEYS["vol_down"], ("vol-", color), lambda: draw_text(size, "\u2212", "VOL", color))
        self._set(KEYS["vol_up"], ("vol+", color), lambda: draw_text(size, "+", "VOL", color))

        if self.tiles[0] != art:
            self.tiles = (art, art and art_tiles(size, art))
        tiles = self.tiles[1]
        for i, key in enumerate(ART_KEYS):
            if tiles:
                self._set(key, ("art", art, i), lambda: tiles[i])
            elif 3 <= i <= 5:            # no cover: the logo across the middle row
                self._set(key, ("logo", i, fg), lambda: draw_logo(size, LOGO[i - 3], fg))
            else:
                self._set(key, ("blank",), lambda: blank(size))


def main():
    while True:
        decks = DeviceManager().enumerate()
        if not decks:
            time.sleep(2)
            continue
        deck = decks[0]
        try:
            deck.open()
            deck.reset()
            deck.set_brightness(70)
            ui = Controller(deck)
            deck.set_key_callback(ui.on_key)
            print(f"connected: {deck.deck_type()} ({deck.key_count()} keys)", flush=True)
            while deck.connected():
                ui.refresh()
                time.sleep(REFRESH)
        except (TransportError, OSError) as e:
            print(f"deck lost: {e}", flush=True)
        finally:
            try:
                deck.close()
            except (TransportError, OSError):
                pass
        time.sleep(2)


if __name__ == "__main__":
    main()
