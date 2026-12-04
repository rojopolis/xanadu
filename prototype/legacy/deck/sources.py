"""Playback sources for Xanadu's controls (Stream Deck and knob): AirPlay through
shairport-sync's MPRIS/D-Bus interfaces on the session bus, and Bluetooth through BlueZ's
AVRCP player on the system bus. Volume goes to the source device itself, so the phone's
slider stays in sync.
"""

from urllib.parse import unquote, urlparse

import dbus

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


def pick_source(sources, current):
    """(source, state): prefer whatever is playing, otherwise stick with `current` if it's
    still there, otherwise anything connected. state is None when nothing is."""
    states = [(src, src.state()) for src in sources]
    for src, st in states:
        if st and st[0] == "playing":
            return src, st
    for src, st in states:
        if src is current and st:
            return src, st
    for src, st in states:
        if st:
            return src, st
    return current, None
