//! Follows shairport-sync's metadata pipe and keeps the latest cover art and title, laid
//! out and traced for the vector tube.

use std::collections::{hash_map::DefaultHasher, BTreeMap};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use image::RgbaImage;
use regex::bytes::Regex;

use crate::card::{build_card, Card, Fonts, ART_MAX};
use crate::text::fit_within;

const SETTLE: Duration = Duration::from_millis(300); // title and cover arrive as separate items

#[derive(Default)]
struct Track {
    pict: Option<(u64, RgbaImage)>, // hash of the received bytes, decoded cover
    title: Option<String>,
}

#[derive(Default)]
pub struct Latest {
    pub card: Option<Arc<Card>>,
    pub version: u64, // bumped whenever the card changes
    pub title: Option<String>,
}

pub struct Metadata {
    latest: Arc<Mutex<Latest>>,
}

impl Metadata {
    pub fn start(pipe: String, dump: String, fonts: Arc<Fonts>, size: u32) -> Metadata {
        let latest = Arc::new(Mutex::new(Latest::default()));
        let track = Arc::new(Mutex::new(Track::default()));
        let (tx, rx) = channel::<()>();

        // Builder: once changes have settled, lay out and trace the card (slow-ish).
        let (out, t) = (latest.clone(), track.clone());
        std::thread::spawn(move || {
            let mut shown: Option<(Option<String>, Option<u64>)> = None;
            while rx.recv().is_ok() {
                loop {
                    match rx.recv_timeout(SETTLE) {
                        Ok(()) => continue,
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                let (pict, title, key) = {
                    let t = t.lock().unwrap();
                    let key = (t.title.clone(), t.pict.as_ref().map(|p| p.0));
                    (t.pict.as_ref().map(|p| p.1.clone()), t.title.clone(), key)
                };
                if shown.as_ref() == Some(&key) {
                    continue; // resent unchanged, e.g. on pause/resume
                }
                shown = Some(key);
                let card = (pict.is_some() || title.is_some())
                    .then(|| Arc::new(build_card(pict.as_ref(), title.as_deref(), size, &fonts.title)));
                let mut l = out.lock().unwrap();
                l.card = card;
                l.title = title;
                l.version += 1;
            }
        });

        std::thread::spawn(move || follow(&pipe, &dump, &track, &tx));
        Metadata { latest }
    }

    /// The current track's title, if any.
    pub fn title(&self) -> Option<String> {
        self.latest.lock().unwrap().title.clone()
    }

    pub fn latest(&self) -> (Option<Arc<Card>>, u64) {
        let l = self.latest.lock().unwrap();
        (l.card.clone(), l.version)
    }
}

/// Load a cover as RGBA, no larger than ART_MAX.
pub fn prepare(data: &[u8]) -> Option<RgbaImage> {
    let img = image::load_from_memory(data).ok()?.to_rgba8();
    Some(fit_within(img, ART_MAX))
}

fn describe(data: &[u8]) -> serde_json::Value {
    if data.is_empty() {
        return serde_json::Value::Null;
    }
    if let Ok(s) = std::str::from_utf8(data) {
        if !s.chars().any(|c| c.is_control()) {
            return s.into();
        }
    }
    if matches!(data.len(), 1 | 2 | 4 | 8) {
        return data.iter().fold(0u64, |v, b| v << 8 | *b as u64).into();
    }
    format!("<{} bytes>", data.len()).into()
}

fn follow(pipe: &str, dump: &str, track: &Mutex<Track>, changed: &Sender<()>) {
    let item = Regex::new(
        r#"(?s-u)<item><type>([0-9a-f]{8})</type><code>([0-9a-f]{8})</code><length>(\d+)</length>(?:\s*<data encoding="base64">\s*(.*?)</data>)?\s*</item>"#,
    )
    .unwrap();
    let mut items = BTreeMap::new(); // "type/code" -> decoded value, for debugging
    loop {
        let Ok(mut f) = std::fs::File::open(pipe) else {
            // blocks until shairport-sync opens it, once it exists
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        let mut buf = Vec::new();
        let mut chunk = vec![0u8; 65536];
        loop {
            let n = match f.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            let mut last = 0;
            for m in item.captures_iter(&buf) {
                let hex = |i| {
                    let s = std::str::from_utf8(&m[i]).unwrap_or("");
                    u32::from_str_radix(s, 16).unwrap_or(0).to_be_bytes()
                };
                let (ty, code) = (hex(1), hex(2));
                let data = m.get(4).map_or(Vec::new(), |d| {
                    let clean: Vec<u8> = d.as_bytes().iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
                    base64::engine::general_purpose::STANDARD.decode(clean).unwrap_or_default()
                });
                on_item(&ty, &code, &data, track, changed);
                let key = format!("{}/{}", String::from_utf8_lossy(&ty), String::from_utf8_lossy(&code));
                items.insert(key, serde_json::json!({"value": describe(&data), "at": clock()}));
                last = m.get(0).unwrap().end();
            }
            if last > 0 {
                buf.drain(..last);
                let tmp = format!("{dump}.tmp");
                if std::fs::write(&tmp, serde_json::to_string_pretty(&items).unwrap()).is_ok() {
                    let _ = std::fs::rename(&tmp, dump);
                }
            }
        }
    }
}

fn on_item(ty: &[u8], code: &[u8], data: &[u8], track: &Mutex<Track>, changed: &Sender<()>) {
    let mut t = track.lock().unwrap();
    match (ty, code) {
        (b"ssnc", b"PICT") => {
            let mut h = DefaultHasher::new();
            data.hash(&mut h);
            t.pict = if data.is_empty() { None } else { prepare(data).map(|img| (h.finish(), img)) };
        }
        (b"core", b"minm") => {
            // track title
            let s = String::from_utf8_lossy(data).trim().to_string();
            t.title = (!s.is_empty()).then_some(s);
        }
        (b"ssnc", b"pend") => {
            // playback session ended
            t.pict = None;
            t.title = None;
        }
        _ => return,
    }
    let _ = changed.send(());
}

/// Local wall-clock time as HH:MM:SS.
fn clock() -> String {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}
