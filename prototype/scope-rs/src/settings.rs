//! Settings chosen from the knob's menu, kept in ~/.local/state/xanadu/settings.json (a
//! persistent bind mount on the appliance). Anything not set there falls back to the
//! command line. The side tubes' mode lives in its own file (scope-mode), shared with
//! the Stream Deck.

use serde_json::{json, Value};

pub const COLOURS: [(&str, &str); 4] = [("green", "40ff70"), ("amber", "ffb000"), ("white", "e6eeff"), ("blue", "4fa8ff")];
pub const BRIGHTNESS: [(&str, f32); 3] = [("low", 0.6), ("medium", 1.0), ("high", 1.45)];

#[derive(Clone, Debug)]
pub struct Prefs {
    pub saver: String,      // all, mandala, clock, one of physics::names(), or none
    pub wait: Option<f64>,  // seconds of silence before the burn-in saver; None = never
    pub colour: String,     // a COLOURS name, or a hex colour from the command line
    pub brightness: String, // a BRIGHTNESS name
    pub menu: String,       // the knob menu's layout: rainbow or dial
}

impl Prefs {
    pub fn load(path: &str, defaults: Prefs) -> Prefs {
        let Some(v) = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
            return defaults;
        };
        let text = |k: &str, d: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or(d).to_string();
        Prefs {
            saver: text("saver", &defaults.saver),
            wait: match v.get("wait") {
                Some(Value::Null) => None,
                Some(w) => w.as_f64().or(defaults.wait),
                None => defaults.wait,
            },
            colour: text("colour", &defaults.colour),
            brightness: text("brightness", &defaults.brightness),
            menu: text("menu", &defaults.menu),
        }
    }

    pub fn save(&self, path: &str) {
        let v = json!({
            "saver": self.saver, "wait": self.wait, "colour": self.colour, "brightness": self.brightness, "menu": self.menu,
        });
        if let Some(dir) = std::path::Path::new(path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = format!("{path}.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&v).unwrap()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// The phosphor tint as RGB 0-1.
    pub fn tint(&self) -> [f32; 3] {
        let hex = COLOURS.iter().find(|c| c.0 == self.colour).map_or(self.colour.as_str(), |c| c.1);
        let ch = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255) as f32 / 255.0;
        [ch(0), ch(2), ch(4)]
    }

    pub fn brightness(&self) -> f32 {
        BRIGHTNESS.iter().find(|b| b.0 == self.brightness).map_or(1.0, |b| b.1)
    }

    pub fn savers(&self) -> Vec<&'static str> {
        let all = || ["mandala", "clock"].into_iter().chain(crate::physics::names());
        match self.saver.as_str() {
            "none" => vec![],
            one => match all().find(|&n| n == one) {
                Some(n) => vec![n],
                None => all().collect(), // "all", or anything unknown
            },
        }
    }
}
