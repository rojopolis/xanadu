#!/usr/bin/env python3
"""Stream Deck controls for the Xanadu prototype.

A 3 x 3 block of keys shows the album art as one picture; the remaining keys drive
whichever source is active: AirPlay (shairport-sync's MPRIS/D-Bus interfaces on the
session bus) or Bluetooth (BlueZ's AVRCP player on the system bus). Keys are only
redrawn when what they show changes. Volume goes to the source device itself, so the
phone's slider stays in sync; with no source connected the volume keys do nothing, so
the Pi's own output stays at 0 dB.

The scope key cycles the scope's side tubes through waveform, spectrum and X-Y; the
choice is kept in ~/.local/state, which survives reboots on the appliance.

Layout (15-key Stream Deck, 5 x 3):

    [ art ][ art ][ art ][ vol - ][ vol + ]
    [ art ][ art ][ art ][ prev  ][ next  ]
    [ art ][ art ][ art ][ play  ][ scope ]
"""

import math
import os
import time
from urllib.parse import unquote, urlparse

import dbus
from PIL import Image, ImageDraw, ImageFont, ImageOps
from StreamDeck.DeviceManager import DeviceManager
from StreamDeck.ImageHelpers import PILHelper
from StreamDeck.Transport.Transport import TransportError

MPRIS_NAME = "org.mpris.MediaPlayer2.ShairportSync"
MPRIS_PATH = "/org/mpris/MediaPlayer2"
MPRIS_PLAYER = "org.mpris.MediaPlayer2.Player"
SPS_NAME = "org.gnome.ShairportSync"
SPS_PATH = "/org/gnome/ShairportSync"
SPS_REMOTE = "org.gnome.ShairportSync.RemoteControl"
BLUEZ_PLAYER = "org.bluez.MediaPlayer1"
BLUEZ_TRANSPORT = "org.bluez.MediaTransport1"
PROPS = "org.freedesktop.DBus.Properties"

BT_VOLUME_STEP = 8         # AVRCP absolute volume is 0-127
REFRESH = 0.5              # seconds between state polls
ART_GAP = 25               # px of picture hidden behind the bezel between keys, so the art lines up

BG = (2, 8, 4)             # scope palette
FG = (120, 255, 150)
DIM = (30, 140, 60)
FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
SCOPE_MODE = os.path.expanduser("~/.local/state/xanadu/scope-mode")   # read by xanadu-scope
SCOPE_MODES = ["waveform", "spectrum", "xy"]

COLS = 5
KEYS = {"vol_down": 3, "vol_up": 4, "prev": 8, "next": 9, "play": 13, "scope": 14}
ART_KEYS = [r * COLS + c for r in range(3) for c in range(3)]   # row-major, top left first


def font(size):
    try:
        return ImageFont.truetype(FONT, size)
    except OSError:
        return ImageFont.load_default(size)


# --- sources -----------------------------------------------------------------

class AirPlay:
    name = "AIRPLAY"

    def __init__(self, bus):
        self.bus = bus

    def state(self):
        """(status, art_path) from shairport-sync's MPRIS interface, or None if it's not running."""
        try:
            props = dbus.Interface(self.bus.get_object(MPRIS_NAME, MPRIS_PATH), PROPS)
            status = str(props.Get(MPRIS_PLAYER, "PlaybackStatus")).lower()
            art = props.Get(MPRIS_PLAYER, "Metadata").get("mpris:artUrl")
        except dbus.DBusException:
            return None
        return status, unquote(urlparse(str(art)).path) if art else None

    def command(self, method):
        player = dbus.Interface(self.bus.get_object(MPRIS_NAME, MPRIS_PATH), MPRIS_PLAYER)
        getattr(player, method)()

    def volume(self):
        """Sender's volume, 0-100."""
        props = dbus.Interface(self.bus.get_object(MPRIS_NAME, MPRIS_PATH), PROPS)
        return round(float(props.Get(MPRIS_PLAYER, "Volume")) * 100)

    def change_volume(self, up):
        # DACP request to the sender, which moves its own slider and sends the new volume back.
        remote = self._remote()
        remote.VolumeUp() if up else remote.VolumeDown()

    def _remote(self):
        return dbus.Interface(self.bus.get_object(SPS_NAME, SPS_PATH), SPS_REMOTE)


class Bluetooth:
    name = "BLUETOOTH"

    def __init__(self, bus):
        self.bus = bus
        self.path = None

    def state(self):
        """(status, None) from the connected phone's AVRCP player, or None if there isn't one."""
        try:
            objects = dbus.Interface(self.bus.get_object("org.bluez", "/"),
                                     "org.freedesktop.DBus.ObjectManager").GetManagedObjects()
        except dbus.DBusException:
            return None
        for path, ifaces in objects.items():
            if BLUEZ_PLAYER in ifaces:
                self.path = path
                return str(ifaces[BLUEZ_PLAYER].get("Status", "stopped")), None
        self.path = None
        return None

    def command(self, method):
        if not self.path:
            return
        player = dbus.Interface(self.bus.get_object("org.bluez", self.path), BLUEZ_PLAYER)
        if method == "PlayPause":     # AVRCP has no toggle
            state = self.state()
            method = "Pause" if state and state[0] == "playing" else "Play"
        getattr(player, method)()

    def _transport(self):
        """Path of the active A2DP transport under this player's device, or None."""
        if not self.path:
            return None
        device = self.path.rsplit("/", 1)[0]
        objects = dbus.Interface(self.bus.get_object("org.bluez", "/"),
                                 "org.freedesktop.DBus.ObjectManager").GetManagedObjects()
        for path, ifaces in objects.items():
            if BLUEZ_TRANSPORT in ifaces and path.startswith(device + "/"):
                return path
        return None

    def volume(self):
        """Phone's absolute volume, 0-100 (None if it doesn't support absolute volume)."""
        path = self._transport()
        if not path:
            return None
        props = dbus.Interface(self.bus.get_object("org.bluez", path), PROPS)
        try:
            return round(int(props.Get(BLUEZ_TRANSPORT, "Volume")) * 100 / 127)
        except dbus.DBusException:
            return None

    def change_volume(self, up):
        # AVRCP absolute volume: BlueZ notifies the phone, which moves its slider.
        path = self._transport()
        if not path:
            return
        props = dbus.Interface(self.bus.get_object("org.bluez", path), PROPS)
        level = int(props.Get(BLUEZ_TRANSPORT, "Volume")) + (BT_VOLUME_STEP if up else -BT_VOLUME_STEP)
        props.Set(BLUEZ_TRANSPORT, "Volume", dbus.UInt16(max(0, min(127, level))))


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


def draw_scope_mode(size, mode):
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
    else:
        pts = [(cx + rx * 0.8 * math.sin(3 * t), cy - ry * 0.95 * math.sin(2 * t))
               for t in (i / n * 2 * math.pi for i in range(n + 1))]
        label = "X-Y"
    d.line(pts, fill=FG, width=2, joint="curve")
    d.text((w / 2, h - 6), label, font=font(int(h * 0.16)), fill=FG, anchor="mb")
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
        """Prefer whatever is playing; otherwise stick with the last active source."""
        states = [(src, src.state()) for src in self.sources]
        for src, st in states:
            if st and st[0] == "playing":
                self.current = src
                return src, st
        for src, st in states:
            if src is self.current and st:
                return src, st
        for src, st in states:
            if st:
                self.current = src
                return src, st
        return self.current, None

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
        color = FG if live else DIM
        size = self.size

        self._set(KEYS["prev"], ("prev", live), lambda: draw_icon(size, "prev", color))
        play_kind = "pause" if status == "playing" else "play"
        self._set(KEYS["play"], (play_kind, live), lambda: draw_icon(size, play_kind, color))
        self._set(KEYS["next"], ("next", live), lambda: draw_icon(size, "next", color))
        mode = scope_mode()
        self._set(KEYS["scope"], ("scope", mode), lambda: draw_scope_mode(size, mode))
        self._set(KEYS["vol_down"], ("vol-", live), lambda: draw_text(size, "\u2212", "VOL", color))
        self._set(KEYS["vol_up"], ("vol+", live), lambda: draw_text(size, "+", "VOL", color))

        if self.tiles[0] != art:
            self.tiles = (art, art and art_tiles(size, art))
        tiles = self.tiles[1]
        for i, key in enumerate(ART_KEYS):
            if tiles:
                self._set(key, ("art", art, i), lambda: tiles[i])
            elif i == 4:                 # no cover: the source in the middle of the block
                self._set(key, ("source", src.name, live),
                          lambda: draw_text(size, "\u25cf" if live else "\u25cb", src.name, color))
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
