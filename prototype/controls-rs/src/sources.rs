//! Playback sources for Xanadu's controls (Stream Deck and knob): AirPlay through
//! shairport-sync's MPRIS/D-Bus interfaces on the session bus, and Bluetooth through BlueZ's
//! AVRCP player on the system bus. Volume goes to the source device itself, so the phone's
//! slider stays in sync.

use std::collections::HashMap;

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const MPRIS_NAME: &str = "org.mpris.MediaPlayer2.ShairportSync";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const SPS_NAME: &str = "org.gnome.ShairportSync";
const SPS_PATH: &str = "/org/gnome/ShairportSync";
const SPS_REMOTE: &str = "org.gnome.ShairportSync.RemoteControl";
const BLUEZ: &str = "org.bluez";
const BLUEZ_PLAYER: &str = "org.bluez.MediaPlayer1";
const BLUEZ_TRANSPORT: &str = "org.bluez.MediaTransport1";
const PROPS: &str = "org.freedesktop.DBus.Properties";

const BT_VOLUME_STEP: i32 = 8; // AVRCP absolute volume is 0-127

/// What a source is doing: its status ("playing", "paused", "stopped") and cover art file.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub status: String,
    pub art: Option<String>,
}

/// Transport commands, named as MPRIS names them.
#[derive(Clone, Copy, Debug)]
pub enum Command {
    PlayPause,
    Next,
    Previous,
}

impl Command {
    fn method(self) -> &'static str {
        match self {
            Command::PlayPause => "PlayPause",
            Command::Next => "Next",
            Command::Previous => "Previous",
        }
    }
}

type Objects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

fn get(bus: &Connection, dest: &str, path: &str, iface: &str, prop: &str) -> zbus::Result<OwnedValue> {
    let reply = bus.call_method(Some(dest), path, Some(PROPS), "Get", &(iface, prop))?;
    Ok(reply.body().deserialize::<OwnedValue>()?)
}

fn managed_objects(bus: &Connection) -> zbus::Result<Objects> {
    let reply = bus.call_method(Some(BLUEZ), "/", Some("org.freedesktop.DBus.ObjectManager"), "GetManagedObjects", &())?;
    Ok(reply.body().deserialize::<Objects>()?)
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::Value(inner) => text(inner),
        _ => None,
    }
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::F64(x) => Some(*x),
        Value::U16(x) => Some(*x as f64),
        Value::U32(x) => Some(*x as f64),
        Value::I32(x) => Some(*x as f64),
        Value::Value(inner) => number(inner),
        _ => None,
    }
}

/// The local path in a file:// URL, percent-decoded.
fn file_path(url: &str) -> String {
    let path = url.strip_prefix("file://").unwrap_or(url);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = path.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct AirPlay {
    bus: Connection,
}

impl AirPlay {
    pub fn new(bus: Connection) -> AirPlay {
        AirPlay { bus }
    }

    /// From shairport-sync's MPRIS interface, or None if it's not running.
    fn state(&self) -> Option<State> {
        let status = get(&self.bus, MPRIS_NAME, MPRIS_PATH, MPRIS_PLAYER, "PlaybackStatus").ok()?;
        let metadata = get(&self.bus, MPRIS_NAME, MPRIS_PATH, MPRIS_PLAYER, "Metadata").ok()?;
        let art = HashMap::<String, OwnedValue>::try_from(metadata)
            .ok()
            .and_then(|m| m.get("mpris:artUrl").and_then(|v| text(v)))
            .filter(|u| !u.is_empty())
            .map(|u| file_path(&u));
        Some(State { status: text(&status)?.to_lowercase(), art })
    }

    fn command(&self, cmd: Command) -> zbus::Result<()> {
        self.bus.call_method(Some(MPRIS_NAME), MPRIS_PATH, Some(MPRIS_PLAYER), cmd.method(), &())?;
        Ok(())
    }

    /// Sender's volume, 0-100.
    fn volume(&self) -> zbus::Result<Option<u8>> {
        let v = get(&self.bus, MPRIS_NAME, MPRIS_PATH, MPRIS_PLAYER, "Volume")?;
        Ok(number(&v).map(|x| (x * 100.0).round().clamp(0.0, 100.0) as u8))
    }

    fn change_volume(&self, up: bool) -> zbus::Result<()> {
        // DACP request to the sender, which moves its own slider and sends the new volume back.
        let method = if up { "VolumeUp" } else { "VolumeDown" };
        self.bus.call_method(Some(SPS_NAME), SPS_PATH, Some(SPS_REMOTE), method, &())?;
        Ok(())
    }
}

pub struct Bluetooth {
    bus: Connection,
    path: std::cell::RefCell<Option<String>>, // the connected phone's AVRCP player
}

impl Bluetooth {
    pub fn new(bus: Connection) -> Bluetooth {
        Bluetooth { bus, path: Default::default() }
    }

    /// From the connected phone's AVRCP player, or None if there isn't one.
    fn state(&self) -> Option<State> {
        let objects = managed_objects(&self.bus).ok()?;
        for (path, ifaces) in &objects {
            if let Some(player) = ifaces.get(BLUEZ_PLAYER) {
                *self.path.borrow_mut() = Some(path.to_string());
                let status = player.get("Status").and_then(|v| text(v)).unwrap_or_else(|| "stopped".into());
                return Some(State { status, art: None });
            }
        }
        *self.path.borrow_mut() = None;
        None
    }

    fn command(&self, cmd: Command) -> zbus::Result<()> {
        let Some(path) = self.path.borrow().clone() else { return Ok(()) };
        let method = match cmd {
            // AVRCP has no toggle
            Command::PlayPause => match self.state() {
                Some(s) if s.status == "playing" => "Pause",
                _ => "Play",
            },
            _ => cmd.method(),
        };
        self.bus.call_method(Some(BLUEZ), path.as_str(), Some(BLUEZ_PLAYER), method, &())?;
        Ok(())
    }

    /// Path of the active A2DP transport under this player's device, or None.
    fn transport(&self) -> zbus::Result<Option<String>> {
        let Some(player) = self.path.borrow().clone() else { return Ok(None) };
        let device = player.rsplit_once('/').map_or(player.as_str(), |d| d.0).to_string() + "/";
        Ok(managed_objects(&self.bus)?
            .into_iter()
            .find(|(path, ifaces)| ifaces.contains_key(BLUEZ_TRANSPORT) && path.as_str().starts_with(&device))
            .map(|(path, _)| path.to_string()))
    }

    /// Phone's absolute volume, 0-100 (None if it doesn't support absolute volume).
    fn volume(&self) -> zbus::Result<Option<u8>> {
        let Some(path) = self.transport()? else { return Ok(None) };
        Ok(get(&self.bus, BLUEZ, &path, BLUEZ_TRANSPORT, "Volume")
            .ok()
            .and_then(|v| number(&v))
            .map(|x| (x * 100.0 / 127.0).round() as u8))
    }

    fn change_volume(&self, up: bool) -> zbus::Result<()> {
        // AVRCP absolute volume: BlueZ notifies the phone, which moves its slider.
        let Some(path) = self.transport()? else { return Ok(()) };
        let now = number(&*get(&self.bus, BLUEZ, &path, BLUEZ_TRANSPORT, "Volume")?).unwrap_or(0.0) as i32;
        let level = (now + if up { BT_VOLUME_STEP } else { -BT_VOLUME_STEP }).clamp(0, 127) as u16;
        self.bus.call_method(Some(BLUEZ), path.as_str(), Some(PROPS), "Set", &(BLUEZ_TRANSPORT, "Volume", Value::from(level)))?;
        Ok(())
    }
}

/// Both sources, and which one the controls are driving.
pub struct Sources {
    airplay: Option<AirPlay>,
    bluetooth: Option<Bluetooth>,
    current: usize, // 0 AirPlay, 1 Bluetooth
}

impl Sources {
    /// Connects to the session bus (AirPlay) and the system bus (Bluetooth); a source whose
    /// bus can't be reached is left out.
    pub fn connect() -> Sources {
        let airplay = Connection::session().map(AirPlay::new).map_err(|e| eprintln!("session bus: {e}")).ok();
        let bluetooth = Connection::system().map(Bluetooth::new).map_err(|e| eprintln!("system bus: {e}")).ok();
        Sources { airplay, bluetooth, current: 0 }
    }

    fn state_of(&self, i: usize) -> Option<State> {
        match i {
            0 => self.airplay.as_ref()?.state(),
            _ => self.bluetooth.as_ref()?.state(),
        }
    }

    /// Picks the source to drive and returns its state (None when nothing is connected):
    /// whatever is playing, otherwise the current one if it's still there, otherwise
    /// anything connected.
    pub fn pick(&mut self) -> Option<State> {
        let states = [self.state_of(0), self.state_of(1)];
        let chosen = (0..2)
            .find(|&i| states[i].as_ref().is_some_and(|s| s.status == "playing"))
            .or_else(|| states[self.current].is_some().then_some(self.current))
            .or_else(|| (0..2).find(|&i| states[i].is_some()));
        match chosen {
            Some(i) => {
                self.current = i;
                states[i].clone()
            }
            None => None,
        }
    }

    pub fn command(&self, cmd: Command) -> zbus::Result<()> {
        match self.current {
            0 => self.airplay.as_ref().map_or(Ok(()), |s| s.command(cmd)),
            _ => self.bluetooth.as_ref().map_or(Ok(()), |s| s.command(cmd)),
        }
    }

    pub fn change_volume(&self, up: bool) -> zbus::Result<()> {
        match self.current {
            0 => self.airplay.as_ref().map_or(Ok(()), |s| s.change_volume(up)),
            _ => self.bluetooth.as_ref().map_or(Ok(()), |s| s.change_volume(up)),
        }
    }

    pub fn volume(&self) -> zbus::Result<Option<u8>> {
        match self.current {
            0 => self.airplay.as_ref().map_or(Ok(None), |s| s.volume()),
            _ => self.bluetooth.as_ref().map_or(Ok(None), |s| s.volume()),
        }
    }
}

/// A D-Bus error's message, for logs.
pub fn describe(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(msg), _) => msg.clone(),
        other => other.to_string(),
    }
}
