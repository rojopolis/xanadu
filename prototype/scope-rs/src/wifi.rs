//! Wi-Fi, through xanadu-wifi (prototype/controls-rs/src/bin/xanadu-wifi.rs): the setup card
//! the vector tube shows while its hotspot is open (a QR code that joins it, its name and
//! password), the NETWORK page's lines, and the menu's requests.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

use qrcode::{Color, EcLevel, QrCode};
use serde_json::Value;

use crate::card::text_strokes;
use crate::text::Font;
use crate::trace::{beam_path, translate, Path, Stroke};

pub const STATE: &str = "/run/xanadu-wifi/state.json";
const SOCKET: &str = "/run/xanadu-wifi/control.sock";
const HATCH: f32 = 1.3; // px between the lines that fill the QR code's light modules
const TRIM: f32 = 1.2; // px the fill stops short of a dark module

fn text<'a>(state: &'a Value, key: &str) -> &'a str {
    state.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Whether the setup hotspot is open.
pub fn hotspot(state: &Option<Value>) -> bool {
    state.as_ref().is_some_and(|s| text(s, "state") == "hotspot")
}

/// Escape a field of a WIFI: QR code.
fn qr_field(s: &str) -> String {
    s.chars().flat_map(|c| if "\\;,:\"".contains(c) { vec!['\\', c] } else { vec![c] }).collect()
}

/// The setup card (b x b px): a QR code that joins the hotspot, its name and password, and
/// why the last attempt to join a network failed, if it did. The code is drawn dark on
/// light, as scanners expect: the beam fills the light modules and a quiet zone round them.
pub fn setup_path(state: &Value, font: &Font, b: f32) -> Option<Path> {
    let (ssid, password) = (text(state, "ssid"), text(state, "password"));
    let data = format!("WIFI:T:WPA;S:{};P:{};;", qr_field(ssid), qr_field(password));
    let qr = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::L).ok()?;
    let (n, quiet) = (qr.width(), 3);
    let cells = n + 2 * quiet;
    let side = b * 0.62;
    let m = side / cells as f32;
    let (x0, y0) = ((b - side) / 2.0, b * 0.02);
    let light = |x: usize, y: usize| {
        x < quiet || y < quiet || x >= n + quiet || y >= n + quiet || qr[(x - quiet, y - quiet)] == Color::Light
    };
    let dark = |x: usize, y: usize| x < cells && y < cells && !light(x, y);
    let per = ((m / HATCH).round() as usize).max(2);
    let mut strokes: Vec<Stroke> = Vec::new();
    for y in 0..cells {
        for k in 0..per {
            let yy = y0 + (y as f32 + (k as f32 + 0.5) / per as f32) * m;
            // the glow spreads light into the dark modules: keep the fill back from them,
            // dropping a module's first or last line next to a dark one above or below
            let lit = |x: usize| {
                x < cells && light(x, y) && !(k == 0 && y > 0 && dark(x, y - 1)) && !(k == per - 1 && dark(x, y + 1))
            };
            let mut start = None;
            for x in 0..=cells {
                match (lit(x), start) {
                    (true, None) => start = Some(x),
                    (false, Some(s)) => {
                        let a = x0 + s as f32 * m + if s > 0 && dark(s - 1, y) { TRIM } else { 0.0 };
                        let z = x0 + x as f32 * m - if dark(x, y) { TRIM } else { 0.0 };
                        strokes.push(vec![[a, yy], [z, yy]]);
                        start = None;
                    }
                    _ => {}
                }
            }
        }
    }
    let mut line = |s: &str, y: f32, w: f32, h: f32| {
        strokes.extend(translate(text_strokes(s, font, w, h), (b - w) / 2.0, y));
    };
    line("SCAN TO SET UP WI-FI", b * 0.665, b * 0.7, b * 0.045);
    line(ssid, b * 0.73, b * 0.8, b * 0.06);
    line(&format!("PASSWORD  {password}"), b * 0.805, b * 0.8, b * 0.06);
    let error = text(state, "error");
    if !error.is_empty() {
        line(error, b * 0.89, b * 0.95, b * 0.045);
    }
    beam_path(vec![], strokes)
}

/// The NETWORK page's lines.
pub fn lines(state: &Option<Value>, ip: Option<String>) -> Vec<String> {
    let Some(s) = state else { return vec!["WI-FI SETUP NOT RUNNING".into(), format!("IP {}", ip.unwrap_or_else(|| "NONE".into()))] };
    let mut out: Vec<String> = match text(s, "state") {
        "hotspot" => vec!["SETUP NETWORK OPEN".into(), text(s, "ssid").into(), format!("PASSWORD {}", text(s, "password"))],
        "connecting" => vec![format!("JOINING {}", text(s, "joining"))],
        "starting" => vec!["CONNECTING".into()],
        _ => {
            let mut v = Vec::new();
            if let Some(w) = s.get("wifi").and_then(Value::as_str) {
                v.push(format!("WI-FI {w}"));
            }
            if s.get("ethernet").and_then(Value::as_bool).unwrap_or(false) {
                v.push("ETHERNET".into());
            }
            if v.is_empty() {
                v.push("NO NETWORK".into());
            }
            v.push(format!("IP {}", ip.unwrap_or_else(|| "NONE".into())));
            v
        }
    };
    let error = text(s, "error");
    if !error.is_empty() {
        out.push(error.into());
    }
    out
}

pub struct Net {
    pub ssid: String,
    pub secure: bool,
}

/// Requests to xanadu-wifi, each on its own thread; scan results come back through poll().
pub struct Client {
    tx: mpsc::Sender<Result<Vec<Net>, String>>,
    rx: mpsc::Receiver<Result<Vec<Net>, String>>,
}

impl Client {
    pub fn new() -> Client {
        let (tx, rx) = mpsc::channel();
        Client { tx, rx }
    }

    pub fn send(&self, req: Value) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let reply = (|| -> std::io::Result<Value> {
                let mut s = UnixStream::connect(SOCKET)?;
                s.write_all(format!("{req}\n").as_bytes())?;
                let mut line = String::new();
                BufReader::new(s).read_line(&mut line)?;
                Ok(serde_json::from_str(&line).unwrap_or(Value::Null))
            })();
            let msg = match reply {
                Ok(v) => match v.get("networks").and_then(Value::as_array) {
                    Some(list) => Ok(list
                        .iter()
                        .filter_map(|n| {
                            Some(Net { ssid: n.get("ssid")?.as_str()?.to_string(), secure: n.get("secure").and_then(Value::as_bool).unwrap_or(true) })
                        })
                        .collect()),
                    None => match v.get("error").and_then(Value::as_str) {
                        Some(e) => Err(e.to_uppercase()),
                        None => return, // done; progress shows in the state file
                    },
                },
                Err(_) => Err("WI-FI SETUP NOT RUNNING".into()),
            };
            let _ = tx.send(msg);
        });
    }

    pub fn poll(&self) -> Vec<Result<Vec<Net>, String>> {
        self.rx.try_iter().collect()
    }
}
