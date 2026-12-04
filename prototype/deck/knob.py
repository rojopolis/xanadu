#!/usr/bin/env python3
"""The knob below the centre scope (a Grayhill optical encoder with a push switch).

A Pico 2 reads it and appears over USB as a HID dial with a button (prototype/knob-fw):
one input device with REL_DIAL, a step per detent, and BTN_0. (Wired to the Pi's GPIOs
through the kernel's rotary-encoder and gpio-key overlays it would instead be REL_X and
KEY_ENTER on two devices; both work.) This turns those into:

    turn               volume of the playing source (the phone's own slider moves)
    click              play / pause
    double click       next track
    triple click       previous track
    press and hold     open the settings menu on the centre scope

While the menu is open (the scope says so over its socket), turns move around the menu,
a click selects and a hold goes back. The same routing drives the scope's easter-egg
game: turn moves the paddle, click serves, hold quits. Volume only changes while a source is connected,
as with the Stream Deck, so the Pi's own output stays at 0 dB.
"""

import argparse
import os
import select
import socket
import time

import dbus
import evdev
from evdev import ecodes

from sources import AirPlay, Bluetooth, pick_source

CLICK_GAP = 0.35   # seconds after a click to wait for another (double/triple click)
HOLD_HINT = 0.3    # seconds held before the scope starts drawing the hold ring (release
                   # after this, before HOLD, is an abandoned hold, not a click)
HOLD = 0.7         # seconds held to open the menu (or go back in it)
VOLUME_EVERY = 0.08  # seconds between volume requests while turning
RETRY = 2.0        # seconds between attempts to find the devices or the scope


TURN = (ecodes.REL_DIAL, ecodes.REL_X)   # the Pico's dial, or the GPIO overlay's axis
PRESS = (ecodes.BTN_0, ecodes.KEY_ENTER)


KNOB_NAME = "Xanadu Knob"   # the Pico's USB product name (the kernel prefixes the maker)


def find_devices(encoder_path=None, button_path=None):
    """(encoder, button) input devices: the Pico knob, found by name (other devices, like
    HDMI-CEC or the DAC's HID controls, also report keys and axes), or the given paths
    (e.g. the GPIO overlays' devices)."""
    if encoder_path or button_path:
        encoder = evdev.InputDevice(encoder_path) if encoder_path else None
        button = evdev.InputDevice(button_path) if button_path else encoder
        return encoder, button
    for path in evdev.list_devices():
        dev = evdev.InputDevice(path)
        if KNOB_NAME in dev.name:
            return dev, dev
    return None, None


class Scope:
    """The scope's control socket: menu commands out, "menu open"/"menu closed" back."""

    def __init__(self, path, verbose=False):
        self.path = path
        self.verbose = verbose
        self.sock = None
        self.tried = 0.0
        self.buf = b""
        self.menu_open = False

    def connect(self):
        if self.sock or time.monotonic() - self.tried < RETRY:
            return
        self.tried = time.monotonic()
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.connect(self.path)
            s.setblocking(False)
            self.sock = s
            print("connected to the scope", flush=True)
        except OSError:
            pass

    def send(self, msg):
        if self.verbose:
            print(f"scope <- {msg}", flush=True)
        self.connect()
        if not self.sock:
            return
        try:
            self.sock.sendall((msg + "\n").encode())
        except OSError:
            self.drop()

    def receive(self):
        try:
            data = self.sock.recv(1024)
        except BlockingIOError:
            return
        except OSError:
            data = b""
        if not data:
            self.drop()
            return
        self.buf += data
        while b"\n" in self.buf:
            line, self.buf = self.buf.split(b"\n", 1)
            if self.verbose:
                print(f"scope -> {line.decode(errors='replace').strip()}", flush=True)
            # the menu and the easter-egg game both take the knob over
            if line.strip() in (b"menu open", b"game on"):
                self.menu_open = True
            elif line.strip() in (b"menu closed", b"game off"):
                self.menu_open = False

    def drop(self):
        if self.sock:
            self.sock.close()
        self.sock = None
        self.menu_open = False


class Media:
    """Playback actions on whichever source is active (or just logged, with --dry-run)."""

    def __init__(self, dry_run):
        self.dry_run = dry_run
        self.sources = [] if dry_run else [AirPlay(dbus.SessionBus()), Bluetooth(dbus.SystemBus())]
        self.current = self.sources[0] if self.sources else None

    def _source(self):
        src, st = pick_source(self.sources, self.current)
        self.current = src
        live = st is not None and st[0] != "stopped"
        return src, live

    def command(self, method):
        if self.dry_run:
            print(f"media: {method}", flush=True)
            return
        src, live = self._source()
        try:
            src.command(method)
        except dbus.DBusException as e:     # e.g. no AirPlay client connected
            print(f"{method}: {e.get_dbus_message()}", flush=True)

    def volume(self, steps):
        """Change the volume by `steps` detents; returns the new volume (0-100) or None."""
        if self.dry_run:
            print(f"media: volume {steps:+d}", flush=True)
            return None
        src, live = self._source()
        if not live:                        # no source: leave the Pi's output alone
            return None
        try:
            for _ in range(abs(steps)):
                src.change_volume(steps > 0)
            return src.volume()
        except dbus.DBusException as e:
            print(f"volume: {e.get_dbus_message()}", flush=True)
            return None


def run(args):
    scope = Scope(args.socket, args.verbose)
    media = Media(args.dry_run)
    while True:
        encoder, button = find_devices(args.encoder, args.button)
        if encoder and button:
            break
        time.sleep(RETRY)
    print(f"knob: {encoder.path} ({encoder.name})" + ("" if button is encoder else f", {button.path} ({button.name})"), flush=True)

    pressed = None        # when the button went down
    hinted = held = spoiled = False
    clicks, click_due = 0, 0.0
    volume_steps, volume_due = 0, 0.0
    while True:
        scope.connect()
        now = time.monotonic()
        # Wake for the next timer: hold thresholds, end of a click run, volume batch.
        due = [now + 1.0]
        if pressed is not None and not held and not spoiled:
            due.append(pressed + (HOLD if hinted else HOLD_HINT))
        if clicks:
            due.append(click_due)
        if volume_steps:
            due.append(volume_due)
        devices = [encoder] if button is encoder else [encoder, button]
        fds = [d.fd for d in devices] + ([scope.sock] if scope.sock else [])
        try:
            ready, _, _ = select.select(fds, [], [], max(0.0, min(due) - now))
        except (OSError, ValueError):
            return  # a device went away: let systemd restart us
        now = time.monotonic()

        if scope.sock and scope.sock in ready:
            scope.receive()

        turned = 0
        for dev in devices:
            if dev.fd not in ready:
                continue
            try:
                events = list(dev.read())
            except OSError:
                return
            for ev in events:
                if ev.type == ecodes.EV_REL and ev.code in TURN:
                    turned += ev.value
                elif ev.type == ecodes.EV_KEY and ev.code in PRESS and ev.value in (0, 1):
                    if ev.value == 1:                          # down
                        pressed, hinted, held, spoiled = now, False, False, False
                    elif pressed is not None:                  # up
                        if hinted and not held:
                            scope.send("cancel")
                        if not held and not spoiled and not hinted:
                            if scope.menu_open:
                                scope.send("click")
                            else:
                                clicks, click_due = clicks + 1, now + CLICK_GAP
                        pressed = None

        if turned:
            if pressed is not None and not held:
                # turning while pressed: neither a click nor a hold
                if hinted:
                    scope.send("cancel")
                spoiled = True
            if scope.menu_open:
                scope.send(f"turn {turned}")
            else:
                if not volume_steps:
                    volume_due = max(volume_due, now)   # at most one request per VOLUME_EVERY
                volume_steps += turned

        if pressed is not None and not held and not spoiled:
            if not hinted and now - pressed >= HOLD_HINT and not scope.menu_open:
                scope.send("holding")
                hinted = True
            if now - pressed >= HOLD:
                held = True
                clicks = 0
                scope.send("back" if scope.menu_open else "menu")

        if clicks and pressed is None and now >= click_due:
            media.command({1: "PlayPause", 2: "Next"}.get(clicks, "Previous"))
            clicks = 0

        if volume_steps and now >= volume_due:
            level = media.volume(volume_steps)
            volume_steps, volume_due = 0, now + VOLUME_EVERY
            if level is not None:
                scope.send(f"volume {level}")


def main():
    runtime = os.environ.get("XDG_RUNTIME_DIR", "/tmp")
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--socket", default=f"{runtime}/xanadu-scope.sock", help="the scope's control socket")
    ap.add_argument("--encoder", help="encoder input device (default: found by its capabilities)")
    ap.add_argument("--button", help="button input device (default: found by its capabilities)")
    ap.add_argument("--dry-run", action="store_true", help="log media actions instead of performing them")
    ap.add_argument("-v", "--verbose", action="store_true", help="log what goes to and from the scope")
    run(ap.parse_args())


if __name__ == "__main__":
    main()
