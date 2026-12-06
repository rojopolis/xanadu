//! The knob's radial menu on the vector tube, and its other overlays: a ring that fills
//! while the knob is held (until the menu opens) and a gauge when the volume changes.
//!
//! Two layouts. Rainbow (the default): the items ride an arc that rises from the bottom
//! of the tube, right above the knob, and slide along it to bring the selection to the
//! apex under a pointer, with the selection and its value inside the arc. Dial: the items
//! sit round a ring that turns to bring the selection to 12 o'clock, with the centre
//! showing where you are, the selection and its value. Either way: turn to move, click to
//! enter or apply, hold to go back (from the top, to close); it closes itself after a while.
//! Typing (a Wi-Fi password) uses a ring of characters: turn to one, click to type it.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::card::{text_strokes, Fonts};
use crate::control::Cmd;
use crate::physics;
use crate::scopes::Mode;
use crate::settings::Prefs;
use crate::trace::{ordered_path, Path, Pt, Stroke};

const IDLE_CLOSE: f64 = 10.0; // seconds without input before the menu closes itself
const OPEN: f64 = 0.25; // seconds to open (and a little less to close)
const HOLD_FILL: f64 = 0.5; // seconds the hold ring takes to fill (the knob opens the menu then)
const VOLUME_SHOW: f64 = 1.5; // seconds the volume gauge stays up
const FLASH: f64 = 0.3; // seconds an applied choice flashes

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    Rainbow,
    Dial,
}

impl Style {
    pub fn parse(s: &str) -> Style {
        if s == "dial" { Style::Dial } else { Style::Rainbow }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    MenuStyle,
    Mode,
    Saver,
    Wait,
    Colour,
    Brightness,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Set(Setting, &'static str),
    CheckUpdates,
    WifiScan,
    WifiJoin(String, String), // network, password
    WifiHotspot,
    WifiForget,
}

/// What an info page's centre shows.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    About,   // `Current::info`
    Network, // `Current::network`
}

#[derive(Clone)]
enum Node {
    Sub(Vec<Item>),
    Info(Page, Vec<Item>), // like Sub, with the centre showing a page
    Set(Setting, &'static str),
    Run(Action),
    Networks,           // the networks in range, found when entered
    Join(String, bool), // one of them, and whether it needs a password
    Rescan,
}

#[derive(Clone)]
struct Item {
    label: String,
    node: Node,
}

fn set(label: &str, s: Setting, v: &'static str) -> Item {
    Item { label: label.into(), node: Node::Set(s, v) }
}

fn sub(label: &str, items: Vec<Item>) -> Item {
    Item { label: label.into(), node: Node::Sub(items) }
}

fn run(label: &str, a: Action) -> Item {
    Item { label: label.into(), node: Node::Run(a) }
}

/// A submenu choosing among physics savers.
fn group(label: &'static str, sims: &[(&'static str, &'static str)]) -> Item {
    sub(label, sims.iter().map(|&(v, l)| set(l, Setting::Saver, v)).collect())
}

fn tree() -> Vec<Item> {
    use Setting::*;
    vec![
        sub("SCOPE", vec![set("WAVE", Mode, "waveform"), set("SPECTRUM", Mode, "spectrum"), set("X-Y", Mode, "xy"), set("VU METER", Mode, "vu")]),
        sub("SAVER", vec![
            set("TAKE TURNS", Saver, "all"),
            set("MANDALA", Saver, "mandala"),
            set("CLOCK", Saver, "clock"),
            group("SPACE", &physics::SPACE),
            group("CHAOS", &physics::CHAOS),
            group("WAVES", &physics::WAVES),
            group("PARTICLES", &physics::PARTICLES),
            group("ATOMS", &physics::ATOMS),
            set("OFF", Saver, "none"),
            sub("WAIT", vec![set("1 MIN", Wait, "60"), set("5 MIN", Wait, "300"), set("15 MIN", Wait, "900"), set("NEVER", Wait, "never")]),
        ]),
        sub("DISPLAY", vec![
            sub("COLOUR", vec![set("GREEN", Colour, "green"), set("AMBER", Colour, "amber"), set("WHITE", Colour, "white"), set("BLUE", Colour, "blue")]),
            sub("BRIGHTNESS", vec![set("LOW", Brightness, "low"), set("MEDIUM", Brightness, "medium"), set("HIGH", Brightness, "high")]),
            sub("MENU", vec![set("RAINBOW", MenuStyle, "rainbow"), set("DIAL", MenuStyle, "dial")]),
        ]),
        Item { label: "NETWORK".into(), node: Node::Info(Page::Network, vec![
            Item { label: "JOIN WI-FI".into(), node: Node::Networks },
            run("PHONE SETUP", Action::WifiHotspot),
            sub("FORGET WI-FI", vec![run("YES, FORGET", Action::WifiForget)]),
        ]) },
        Item { label: "INFO".into(), node: Node::Info(Page::About, vec![run("CHECK UPDATES", Action::CheckUpdates)]) },
    ]
}

/// What the menu needs to know to show current values.
pub struct Current<'a> {
    pub mode: Mode,
    pub prefs: &'a Prefs,
    pub info: &'a [String],
    pub network: &'a [String],
}

impl Current<'_> {
    fn page(&self, p: Page) -> &[String] {
        match p {
            Page::About => self.info,
            Page::Network => self.network,
        }
    }
}

fn value(s: Setting, cur: &Current) -> String {
    match s {
        Setting::Mode => match cur.mode {
            Mode::Waveform => "waveform",
            Mode::Spectrum => "spectrum",
            Mode::Xy => "xy",
            Mode::Vu => "vu",
        }
        .into(),
        Setting::Saver => cur.prefs.saver.clone(),
        Setting::Wait => cur.prefs.wait.map_or("never".into(), |w| format!("{}", w.round() as i64)),
        Setting::Colour => cur.prefs.colour.clone(),
        Setting::Brightness => cur.prefs.brightness.clone(),
        Setting::MenuStyle => cur.prefs.menu.clone(),
    }
}

fn active(item: &Item, cur: &Current) -> bool {
    matches!(item.node, Node::Set(s, v) if value(s, cur) == v)
}

/// A submenu's current settings, e.g. "TAKE TURNS · 1 MIN".
fn summary(items: &[Item], cur: &Current) -> String {
    let mut parts: Vec<String> = Vec::new();
    for it in items {
        match &it.node {
            Node::Set(..) if active(it, cur) => parts.push(it.label.clone()),
            Node::Sub(children) => {
                let s = summary(children, cur);
                if !s.is_empty() {
                    parts.push(s);
                }
            }
            _ => {}
        }
    }
    parts.join(" · ")
}

struct Level {
    title: String,
    items: Vec<Item>,
    info: Option<Page>,
    networks: bool, // the list of networks in range
    selected: usize,
    pos: f32,      // displayed selection (eases towards `selected`)
    hl: (f32, f32), // rainbow highlight's angular extent (eases to the selection's)
}

impl Level {
    fn new(title: &str, items: Vec<Item>) -> Level {
        Level { title: title.into(), items, info: None, networks: false, selected: 0, pos: 0.0, hl: (0.0, 0.0) }
    }
}

const SEARCHING: &str = "SEARCHING";
const MOST_NETWORKS: usize = 8; // the strongest; more won't fit the rainbow legibly
const TYPING_CLOSE: f64 = 90.0; // seconds without input before a half-typed password is dropped

/// Character pages, each with the name its key shows on the page before.
const PAGES: [(&str, &str); 4] = [
    ("abc", "abcdefghijklmnopqrstuvwxyz"),
    ("ABC", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
    ("123", "0123456789"),
    ("#+=", "!@#$%&*?-_.,:;'\"/\\()[]{}<>=+^~`|"),
];

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Done,
    Delete,
    Page,
    Space,
    Char(char),
}

/// Typing a password: a ring of keys that turns to bring the selection to the pointer.
struct Keyboard {
    ssid: String,
    typed: String,
    page: usize,
    selected: usize,
    pos: f32,
}

impl Keyboard {
    fn new(ssid: String) -> Keyboard {
        Keyboard { ssid, typed: String::new(), page: 0, selected: 3, pos: 3.0 }
    }

    fn keys(&self) -> Vec<Key> {
        let mut k = vec![Key::Done, Key::Delete, Key::Page];
        if self.page == 2 {
            k.push(Key::Space);
        }
        k.extend(PAGES[self.page].1.chars().map(Key::Char));
        k
    }

    fn label(&self, k: Key) -> String {
        match k {
            Key::Done => "OK".into(),
            Key::Delete => "DEL".into(),
            Key::Page => PAGES[(self.page + 1) % PAGES.len()].0.into(),
            Key::Space => "SPACE".into(),
            Key::Char(c) => c.to_string(),
        }
    }

    /// Press the selected key. Returns the password when done.
    fn press(&mut self) -> Option<String> {
        match self.keys()[self.selected] {
            Key::Done => return Some(self.typed.clone()),
            Key::Delete => {
                self.typed.pop();
            }
            Key::Page => {
                self.page = (self.page + 1) % PAGES.len();
                let n = self.keys().len();
                self.selected = self.selected.min(n - 1);
                self.pos = self.pos.min(n as f32 - 1.0);
            }
            Key::Space => self.typed.push(' '),
            Key::Char(c) => self.typed.push(c),
        }
        None
    }
}

pub struct Ui {
    fonts: Arc<Fonts>,
    style: Style,
    text: HashMap<(String, u32, u32), Vec<Stroke>>,
    masks: HashMap<String, Arc<image::RgbaImage>>, // label coverage, for knocking letters out
    stack: Vec<Level>,
    opened: f64,
    closing: Option<f64>,
    last_input: f64,
    flash: f64,
    hold: Option<f64>,
    volume: Option<(u32, f64)>,
    keyboard: Option<Keyboard>,
    drawn: bool, // drew something last frame
}

impl Ui {
    pub fn new(fonts: Arc<Fonts>, style: Style) -> Ui {
        Ui {
            fonts, style, text: HashMap::new(), masks: HashMap::new(), stack: Vec::new(), opened: 0.0, closing: None, last_input: 0.0, flash: -1.0,
            hold: None, volume: None, keyboard: None, drawn: false,
        }
    }

    pub fn set_style(&mut self, style: Style) {
        self.style = style;
        for l in &mut self.stack {
            l.pos = l.selected as f32;
        }
    }

    pub fn is_open(&self) -> bool {
        !self.stack.is_empty() && self.closing.is_none()
    }

    fn open(&mut self, now: f64) {
        self.stack = vec![Level::new("MENU", tree())];
        self.keyboard = None;
        self.opened = now;
        self.closing = None;
        self.hold = None;
        self.volume = None;
    }

    /// Handle a command from the knob. Returns an action to apply, and a reply to send.
    pub fn command(&mut self, cmd: Cmd, now: f64) -> (Option<Action>, Option<&'static str>) {
        self.last_input = now;
        let open = self.is_open();
        if let (Some(kb), true) = (self.keyboard.as_mut(), open) {
            match cmd {
                Cmd::Turn(n) => kb.selected = (kb.selected as i32 + n).rem_euclid(kb.keys().len() as i32) as usize,
                Cmd::Click => {
                    self.flash = now;
                    if let Some(psk) = kb.press() {
                        // joining: back to the NETWORK page to watch it happen
                        let ssid = std::mem::take(&mut kb.ssid);
                        self.close_keyboard();
                        if self.stack.last().is_some_and(|l| l.networks) {
                            self.stack.pop();
                        }
                        return (Some(Action::WifiJoin(ssid, psk)), None);
                    }
                }
                Cmd::Back => self.close_keyboard(),
                _ => {}
            }
            return (None, None);
        }
        match cmd {
            Cmd::Holding if !open => self.hold = Some(now),
            Cmd::Cancel => self.hold = None,
            Cmd::Menu if !open => {
                self.open(now);
                return (None, Some("menu open"));
            }
            Cmd::Volume(v) if !open => self.volume = Some((v.min(100), now)),
            Cmd::Turn(n) if open => {
                let l = self.stack.last_mut().unwrap();
                let len = l.items.len() as i32;
                l.selected = (l.selected as i32 + n).rem_euclid(len) as usize;
            }
            Cmd::Click if open => {
                let l = self.stack.last().unwrap();
                let it = l.items[l.selected].clone();
                match it.node {
                    Node::Sub(items) => self.stack.push(Level::new(&it.label, items)),
                    Node::Info(page, items) => self.stack.push(Level { info: Some(page), ..Level::new(&it.label, items) }),
                    Node::Networks => {
                        self.stack.push(Level { networks: true, ..Level::new(&it.label, vec![Item { label: SEARCHING.into(), node: Node::Rescan }]) });
                        return (Some(Action::WifiScan), None);
                    }
                    Node::Rescan => {
                        let l = self.stack.last_mut().unwrap();
                        (l.items, l.selected) = (vec![Item { label: SEARCHING.into(), node: Node::Rescan }], 0);
                        return (Some(Action::WifiScan), None);
                    }
                    Node::Join(ssid, true) => self.keyboard = Some(Keyboard::new(ssid)),
                    Node::Join(ssid, false) => {
                        self.flash = now;
                        self.stack.pop();
                        return (Some(Action::WifiJoin(ssid, String::new())), None);
                    }
                    Node::Set(s, v) => {
                        self.flash = now;
                        return (Some(Action::Set(s, v)), None);
                    }
                    Node::Run(a) => {
                        self.flash = now;
                        return (Some(a), None);
                    }
                }
            }
            Cmd::Back if open => {
                if self.stack.len() > 1 {
                    self.stack.pop();
                } else {
                    self.closing = Some(now);
                    return (None, Some("menu closed"));
                }
            }
            _ => {}
        }
        (None, None)
    }

    fn close_keyboard(&mut self) {
        self.keyboard = None;
        self.text.clear(); // don't keep the password's strokes about
    }

    /// The networks in range (or why there aren't any), for the list if it's showing.
    pub fn networks(&mut self, found: Result<Vec<crate::wifi::Net>, String>) {
        let Some(l) = self.stack.iter_mut().rev().find(|l| l.networks) else { return };
        l.items = match found {
            Ok(nets) if !nets.is_empty() => nets
                .into_iter()
                .take(MOST_NETWORKS)
                .map(|n| Item { label: short(&n.ssid), node: Node::Join(n.ssid, n.secure) })
                .collect(),
            Ok(_) => vec![Item { label: "NONE FOUND".into(), node: Node::Rescan }],
            Err(e) => vec![Item { label: e, node: Node::Rescan }],
        };
        l.selected = l.selected.min(l.items.len() - 1);
        l.pos = l.pos.min(l.items.len() as f32 - 1.0);
        l.hl = (0.0, 0.0);
    }

    /// Housekeeping: close an idle menu. Returns a reply to send.
    pub fn tick(&mut self, now: f64) -> Option<&'static str> {
        let wait = if self.keyboard.is_some() { TYPING_CLOSE } else { IDLE_CLOSE };
        if self.is_open() && now - self.last_input > wait {
            self.close_keyboard();
            self.closing = Some(now);
            return Some("menu closed");
        }
        if self.closing.is_some_and(|t| now - t > OPEN * 0.8) {
            self.stack.clear();
            self.closing = None;
        }
        if self.volume.is_some_and(|(_, t)| now - t > VOLUME_SHOW) {
            self.volume = None;
        }
        None
    }

    fn text(&mut self, s: &str, w: f32, h: f32, big: bool) -> Vec<Stroke> {
        let key = (s.to_string(), w.round() as u32, h.round() as u32 + if big { 10000 } else { 0 });
        if !self.text.contains_key(&key) {
            let font = &self.fonts.title;
            self.text.insert(key.clone(), text_strokes(s, font, w, h));
        }
        self.text[&key].clone()
    }

    /// `s` fitted in a w x h box centred on `c`.
    fn label(&mut self, out: &mut Vec<Stroke>, s: &str, c: Pt, w: f32, h: f32) {
        for st in self.text(s, w, h, false) {
            out.push(st.into_iter().map(|p| [p[0] + c[0] - w / 2.0, p[1] + c[1] - h / 2.0]).collect());
        }
    }

    /// What to draw this frame (in a picture box of `size` px, centred in a tube of `tube`
    /// px), and whether it's a new drawing.
    pub fn path(&mut self, now: f64, dt: f32, cur: &Current, size: f32, tube: f32) -> Option<(Path, bool)> {
        let band = Band::new(size, tube);
        let rainbow = self.style == Style::Rainbow;
        // the rainbow grows out of the knob, below the middle of the tube's bottom edge
        let c = if rainbow { [size / 2.0, band.bottom] } else { [size / 2.0, size / 2.0] };
        let mut out: Vec<Stroke> = Vec::new();
        let mut scale = 1.0f32;

        if !self.stack.is_empty() {
            scale = match self.closing {
                Some(t) => 1.0 - ((now - t) / (OPEN * 0.8)).clamp(0.0, 1.0) as f32,
                None => ((now - self.opened) / OPEN).clamp(0.0, 1.0) as f32,
            };
            scale = scale * scale * (3.0 - 2.0 * scale);
            if self.keyboard.is_some() {
                self.draw_keyboard(&mut out, now, dt, size);
            } else if rainbow {
                self.draw_rainbow(&mut out, now, dt, cur, size, &band);
            } else {
                self.draw_menu(&mut out, now, dt, cur, size);
            }
        } else if let (Some(t0), true) = (self.hold, rainbow) {
            // the band's lines sweep in from the left
            let f = ((now - t0) / HOLD_FILL).clamp(0.0, 1.0) as f32;
            let end = -band.half + 2.0 * band.half * f.max(0.01);
            out.push(band.line(band.r_out, -band.half, end));
            out.push(band.line(band.r_in, -band.half, end));
        } else if let (Some((v, _)), true) = (self.volume, rainbow) {
            // the band, filled bright from the left to the volume
            out.push(band.line(band.r_out, -band.half, band.half));
            out.push(band.line(band.r_in, -band.half, band.half));
            let end = -band.half + 2.0 * band.half * (v as f32 / 100.0);
            out.extend(band.fill(-band.half, end, &|_, _| false));
            self.label(&mut out, &format!("VOLUME  {v}"), [size / 2.0, band.apex_top() - size * 0.05], size * 0.45, size * 0.05);
        } else if let Some(t0) = self.hold {
            let f = ((now - t0) / HOLD_FILL).clamp(0.0, 1.0) as f32;
            let r = size * 0.46;
            out.push(arc(c, r, -PI / 2.0, -PI / 2.0 + TAU * f.max(0.01)));
            out.push(arc(c, r * 0.97, -PI / 2.0, -PI / 2.0 + TAU * f.max(0.01)));
        } else if let Some((v, _)) = self.volume {
            // a 270° gauge, open at the bottom, filled to the volume
            let (a0, span) = (PI * 0.75, PI * 1.5);
            let r = size * 0.4;
            out.push(arc(c, r, a0, a0 + span));
            let f = v as f32 / 100.0;
            for k in 1..=3 {
                out.push(arc(c, r - size * 0.018 * k as f32, a0, a0 + span * f.max(0.005)));
            }
            self.label(&mut out, &format!("{v}"), [c[0], c[1] - size * 0.02], size * 0.36, size * 0.2);
            self.label(&mut out, "VOLUME", [c[0], c[1] + size * 0.16], size * 0.3, size * 0.05);
        }

        if out.is_empty() {
            self.drawn = false;
            return None;
        }
        let strokes: Vec<Stroke> = if scale < 1.0 {
            out.into_iter().map(|s| s.into_iter().map(|p| [c[0] + (p[0] - c[0]) * scale, c[1] + (p[1] - c[1]) * scale]).collect()).collect()
        } else {
            out
        };
        let restart = !self.drawn;
        self.drawn = true;
        ordered_path(&strokes).map(|p| (p, restart))
    }

    fn draw_menu(&mut self, out: &mut Vec<Stroke>, now: f64, dt: f32, cur: &Current, size: f32) {
        let c = [size / 2.0, size / 2.0];
        let level = self.stack.last_mut().unwrap();
        let n = level.items.len();
        // ease the dial round, the short way
        let mut d = level.selected as f32 - level.pos;
        if d > n as f32 / 2.0 {
            d -= n as f32;
        } else if d < -(n as f32) / 2.0 {
            d += n as f32;
        }
        level.pos = (level.pos + d * (1.0 - (-dt * 12.0).exp())).rem_euclid(n as f32);
        let (pos, selected, title, info) = (level.pos, level.selected, level.title.clone(), level.info);
        let items = level.items.clone();

        // bezel, a tick per item, and the pointer at 12 o'clock
        let bez = size * 0.47;
        out.push(arc(c, bez, 0.0, TAU));
        for i in 0..n {
            let a = -PI / 2.0 + (i as f32 - pos) * TAU / n as f32;
            out.push(vec![polar(c, a, bez * 0.95), polar(c, a, bez)]);
        }
        out.push(vec![[c[0] - size * 0.02, c[1] - bez - size * 0.035], [c[0], c[1] - bez + size * 0.005],
                      [c[0] + size * 0.02, c[1] - bez - size * 0.035], [c[0] - size * 0.02, c[1] - bez - size * 0.035]]);

        // items round the ring; the active choice gets a dot
        let ring = size * 0.355;
        let flash = now - self.flash < FLASH;
        for (i, it) in items.iter().enumerate() {
            let a = -PI / 2.0 + (i as f32 - pos) * TAU / n as f32;
            let p = polar(c, a, ring);
            let (w, h) = (size * 0.24, size * 0.05);
            self.label(out, &it.label, p, w, h);
            if i == selected && flash {
                self.label(out, &it.label, p, w, h); // twice as bright for a moment
            }
            if active(it, cur) {
                out.push(arc(polar(c, a, ring - size * 0.05), size * 0.01, 0.0, TAU));
            }
        }

        // centre: where we are, the selection, its value (or the info page)
        let sel = &items[selected];
        if let Some(page) = info {
            self.label(out, &title, [c[0], c[1] - size * 0.15], size * 0.3, size * 0.045);
            let lines: Vec<String> = cur.page(page).to_vec();
            for (k, line) in lines.iter().enumerate() {
                self.label(out, line, [c[0], c[1] - size * 0.06 + k as f32 * size * 0.065], size * 0.5, size * 0.042);
            }
            return;
        }
        self.label(out, &title, [c[0], c[1] - size * 0.12], size * 0.3, size * 0.04);
        self.label(out, &sel.label, [c[0], c[1] - size * 0.02], size * 0.48, size * 0.085);
        if flash {
            self.label(out, &sel.label, [c[0], c[1] - size * 0.02], size * 0.48, size * 0.085);
        }
        let note = note(sel, cur);
        if !note.is_empty() {
            self.label(out, &note, [c[0], c[1] + size * 0.08], size * 0.5, size * 0.04);
        }
    }
}

/// The rainbow: a shallow band across the full width of the tube's lower part, between
/// two concentric arcs, centred far below the tube. Angles are from the vertical through
/// the centre (0 at the apex, negative to the left).
struct Band {
    c: Pt,
    r_out: f32,
    r_in: f32,
    half: f32,   // half the arc's angle
    bottom: f32, // y of the band's ends (just above the tube's bottom edge)
}

impl Band {
    fn new(size: f32, tube: f32) -> Band {
        let inset = (tube - size) / 2.0;
        let half = 38f32.to_radians();
        let reach = tube / 2.0 - tube * 0.035; // to the glass's edge
        let r_out = reach / half.sin();
        let bottom = size + inset - tube * 0.1; // clear of the rounded corners
        let c = [size / 2.0, bottom + r_out * half.cos()];
        Band { c, r_out, r_in: r_out - size * 0.1, half, bottom }
    }

    fn mid(&self) -> f32 {
        (self.r_out + self.r_in) / 2.0
    }

    fn apex_top(&self) -> f32 {
        self.c[1] - self.r_out
    }

    fn at(&self, a: f32, r: f32) -> Pt {
        [self.c[0] + r * a.sin(), self.c[1] - r * a.cos()]
    }

    fn line(&self, r: f32, a0: f32, a1: f32) -> Stroke {
        let n = (((a1 - a0).abs() * r / 3.0) as usize).max(2);
        (0..=n).map(|i| self.at(a0 + (a1 - a0) * i as f32 / n as f32, r)).collect()
    }

    /// Bright fill between angles a0 and a1: lines along the arc, close enough to merge,
    /// broken where `dark(angle, radius)` (letters knocked out).
    fn fill(&self, a0: f32, a1: f32, dark: &dyn Fn(f32, f32) -> bool) -> Vec<Stroke> {
        let mut out = Vec::new();
        let gap = 1.6;
        let mut r = self.r_in + gap;
        let mut row = 0;
        while r < self.r_out - gap * 0.5 {
            let step = 1.0 / r; // ~1 px
            let n = ((a1 - a0) / step).max(1.0) as usize;
            let mut run: Stroke = Vec::new();
            let flush = |run: &mut Stroke, out: &mut Vec<Stroke>| {
                if run.len() > 1 {
                    out.push(std::mem::take(run));
                }
                run.clear();
            };
            for k in 0..=n {
                // alternate direction each row, so the beam zigzags instead of flying back
                let t = if row % 2 == 0 { k as f32 / n as f32 } else { 1.0 - k as f32 / n as f32 };
                let a = a0 + (a1 - a0) * t;
                if dark(a, r) {
                    flush(&mut run, &mut out);
                } else if k % 3 == 0 || k == n {
                    run.push(self.at(a, r));
                } else if run.is_empty() {
                    run.push(self.at(a, r));
                }
            }
            flush(&mut run, &mut out);
            r += gap;
            row += 1;
        }
        out
    }
}

/// A label laid out on the band: its angular extent and the text box mapped onto it.
struct Slot {
    a0: f32,
    a1: f32,
    w: f32, // text box, px (along the arc x across)
    h: f32,
}

impl Slot {
    fn centre(&self) -> f32 {
        (self.a0 + self.a1) / 2.0
    }
    /// A point of the text box (x right, y down) on the band.
    fn place(&self, band: &Band, p: Pt) -> Pt {
        let r = band.mid() + self.h / 2.0 - p[1];
        band.at(self.centre() + (p[0] - self.w / 2.0) / band.mid(), r)
    }
    /// The text box coordinates of a point on the band, if it falls inside the box.
    fn local(&self, band: &Band, a: f32, r: f32) -> Option<Pt> {
        let x = (a - self.centre()) * band.mid() + self.w / 2.0;
        let y = band.mid() + self.h / 2.0 - r;
        (x >= 0.0 && x < self.w && y >= 0.0 && y < self.h).then_some([x, y])
    }
}

impl Ui {
    /// Lay the items out across the band, each getting room for its label.
    fn slots(&self, items: &[Item], band: &Band, size: f32) -> Vec<Slot> {
        let font = &self.fonts.title;
        let mut h = (band.r_out - band.r_in) * 0.66;
        let pad = size * 0.05;
        let natural = |h: f32| -> Vec<f32> {
            items.iter().map(|it| {
                let (w, fh) = font.size(&it.label);
                w as f32 * h / fh as f32
            }).collect()
        };
        let avail = band.mid() * 2.0 * band.half;
        let mut widths = natural(h);
        let need: f32 = widths.iter().sum::<f32>() + pad * items.len() as f32;
        if need > avail {
            h *= (avail - pad * items.len() as f32) / widths.iter().sum::<f32>();
            widths = natural(h);
        }
        let slack = (avail - widths.iter().sum::<f32>()) / items.len() as f32;
        let mut a = -band.half;
        widths
            .iter()
            .map(|&w| {
                let span = (w + slack) / band.mid();
                let slot = Slot { a0: a, a1: a + span, w, h };
                a += span;
                slot
            })
            .collect()
    }

    fn coverage(&mut self, label: &str) -> Arc<image::RgbaImage> {
        if !self.masks.contains_key(label) {
            let img = self.fonts.title.render(label, [255, 255, 255], None);
            self.masks.insert(label.to_string(), Arc::new(img));
        }
        self.masks[label].clone()
    }

    fn draw_rainbow(&mut self, out: &mut Vec<Stroke>, now: f64, dt: f32, cur: &Current, size: f32, band: &Band) {
        let level = self.stack.last_mut().unwrap();
        let (selected, title, info) = (level.selected, level.title.clone(), level.info);
        let items = level.items.clone();
        let slots = self.slots(&items, band, size);

        // the highlight eases from item to item
        let sel = &slots[selected];
        let inset = 0.004;
        let target = (sel.a0 + inset, sel.a1 - inset);
        let level = self.stack.last_mut().unwrap();
        if level.pos.is_nan() || level.hl.0 == level.hl.1 {
            level.hl = target;
        }
        let k = 1.0 - (-dt * 14.0).exp();
        level.hl = (level.hl.0 + (target.0 - level.hl.0) * k, level.hl.1 + (target.1 - level.hl.1) * k);
        let hl = level.hl;

        // the band's lines and the dividers between items
        out.push(band.line(band.r_out, -band.half, band.half));
        out.push(band.line(band.r_in, -band.half, band.half));
        for sl in &slots[1..] {
            if sl.a0 < hl.0 || sl.a0 > hl.1 {
                out.push(vec![band.at(sl.a0, band.r_in), band.at(sl.a0, band.r_out)]);
            }
        }

        // labels: bright outlines on dark, except under the highlight
        let in_hl = |p: &Pt| {
            let a = (p[0] - band.c[0]).atan2(band.c[1] - p[1]);
            a >= hl.0 && a <= hl.1
        };
        for (it, sl) in items.iter().zip(&slots) {
            for st in self.text(&it.label, sl.w, sl.h, false) {
                let mut run: Stroke = Vec::new();
                for p in st {
                    let q = sl.place(band, p);
                    if in_hl(&q) {
                        if run.len() > 1 {
                            out.push(std::mem::take(&mut run));
                        }
                        run.clear();
                    } else {
                        run.push(q);
                    }
                }
                if run.len() > 1 {
                    out.push(run);
                }
            }
            if active(it, cur) {
                out.push(arc(band.at(sl.centre(), band.r_out + size * 0.025), size * 0.009, 0.0, TAU));
            }
        }

        // the highlight: bright, with the letters under it knocked out
        let masks: Vec<(Arc<image::RgbaImage>, &Slot)> = items.iter().zip(&slots).map(|(it, sl)| (self.coverage(&it.label), sl)).collect();
        let dark = |a: f32, r: f32| {
            masks.iter().any(|(m, sl)| {
                sl.local(band, a, r).is_some_and(|p| {
                    // knock out a little wider than the letters, or the glow fills them in
                    let (sx, sy) = (m.width() as f32 / sl.w, m.height() as f32 / sl.h);
                    [[0.0, 0.0], [-0.9, 0.0], [0.9, 0.0], [0.0, -0.9], [0.0, 0.9]].iter().any(|d: &[f32; 2]| {
                        let (x, y) = ((p[0] + d[0]) * sx, (p[1] + d[1]) * sy);
                        x >= 0.0 && y >= 0.0 && m.get_pixel((x as u32).min(m.width() - 1), (y as u32).min(m.height() - 1))[3] > 60
                    })
                })
            })
        };
        out.extend(band.fill(hl.0, hl.1, &dark));
        if now - self.flash < FLASH {
            out.extend(band.fill(hl.0, hl.1, &dark)); // applied: brighter for a moment
        }

        // above the apex: where we are and the selection's value (or the info page)
        let it = &items[selected];
        let top = band.apex_top();
        if let Some(page) = info {
            let lines = cur.page(page).to_vec();
            for (k, line) in lines.iter().rev().enumerate() {
                self.label(out, line, [size / 2.0, top - size * (0.05 + 0.055 * k as f32)], size * 0.5, size * 0.036);
            }
            self.label(out, &title, [size / 2.0, top - size * (0.11 + 0.055 * lines.len() as f32)], size * 0.3, size * 0.03);
            return;
        }
        let note = note(it, cur);
        self.label(out, &title, [size / 2.0, top - size * 0.1], size * 0.3, size * 0.03);
        if !note.is_empty() {
            self.label(out, &note, [size / 2.0, top - size * 0.05], size * 0.6, size * 0.036);
        }
    }
}

/// A network's name, shortened to fit the menu.
fn short(name: &str) -> String {
    const MOST: usize = 14;
    if name.chars().count() <= MOST { name.into() } else { name.chars().take(MOST - 1).chain(['…']).collect() }
}

/// The line under the selection, saying what it is or does.
fn note(it: &Item, cur: &Current) -> String {
    match &it.node {
        Node::Sub(children) => summary(children, cur),
        Node::Set(..) if active(it, cur) => "CURRENT".into(),
        Node::Set(..) => "CLICK TO SET".into(),
        Node::Info(Page::About, _) => "VERSION · UPDATES".into(),
        Node::Info(Page::Network, _) => cur.network.first().cloned().unwrap_or_default(),
        Node::Run(_) => "CLICK".into(),
        Node::Networks => "CHOOSE A NETWORK".into(),
        Node::Join(_, true) => "CLICK TO ENTER ITS PASSWORD".into(),
        Node::Join(_, false) => "OPEN · CLICK TO JOIN".into(),
        Node::Rescan if it.label == SEARCHING => String::new(),
        Node::Rescan => "CLICK TO SEARCH AGAIN".into(),
    }
}

impl Ui {
    /// Typing a password: the keys round a ring that turns to bring the selection to the
    /// pointer at 12 o'clock; in the middle, the network, what's typed and the selected key.
    fn draw_keyboard(&mut self, out: &mut Vec<Stroke>, now: f64, dt: f32, size: f32) {
        let c = [size / 2.0, size / 2.0];
        let kb = self.keyboard.as_mut().unwrap();
        let keys = kb.keys();
        let n = keys.len();
        let mut d = kb.selected as f32 - kb.pos;
        if d > n as f32 / 2.0 {
            d -= n as f32;
        } else if d < -(n as f32) / 2.0 {
            d += n as f32;
        }
        kb.pos = (kb.pos + d * (1.0 - (-dt * 14.0).exp())).rem_euclid(n as f32);
        let (pos, selected) = (kb.pos, kb.selected);
        let labels: Vec<String> = keys.iter().map(|&k| kb.label(k)).collect();
        let tail: String = kb.typed.chars().rev().take(18).collect::<Vec<_>>().into_iter().rev().collect();
        let (title, typed) = (format!("PASSWORD FOR {}", kb.ssid), format!("{tail}_"));

        let bez = size * 0.47;
        out.push(arc(c, bez, 0.0, TAU));
        out.push(vec![[c[0] - size * 0.02, c[1] - bez - size * 0.035], [c[0], c[1] - bez + size * 0.005],
                      [c[0] + size * 0.02, c[1] - bez - size * 0.035], [c[0] - size * 0.02, c[1] - bez - size * 0.035]]);
        let ring = size * 0.405;
        for (i, l) in labels.iter().enumerate() {
            let a = -PI / 2.0 + (i as f32 - pos) * TAU / n as f32;
            // a wide box, so every character is fitted to the same height and keeps its size
            let (w, h) = if l.chars().count() == 1 { (size * 0.08, size * 0.045) } else { (size * 0.09, size * 0.03) };
            self.label(out, l, polar(c, a, ring), w, h);
        }
        self.label(out, &title, [c[0], c[1] - size * 0.2], size * 0.5, size * 0.035);
        self.label(out, &typed, [c[0], c[1] - size * 0.1], size * 0.56, size * 0.07);
        let big = &labels[selected];
        let w = if big.chars().count() == 1 { size * 0.1 } else { size * 0.26 };
        self.label(out, big, [c[0], c[1] + size * 0.08], w, size * 0.12);
        if now - self.flash < FLASH {
            self.label(out, big, [c[0], c[1] + size * 0.08], w, size * 0.12);
        }
        self.label(out, "HOLD TO CANCEL", [c[0], c[1] + size * 0.23], size * 0.3, size * 0.028);
    }
}

fn polar(c: Pt, a: f32, r: f32) -> Pt {
    [c[0] + r * a.cos(), c[1] + r * a.sin()]
}

fn arc(c: Pt, r: f32, a0: f32, a1: f32) -> Stroke {
    let n = (((a1 - a0).abs() * r / 3.0) as usize).clamp(6, 600);
    (0..=n).map(|i| polar(c, a0 + (a1 - a0) * i as f32 / n as f32, r)).collect()
}
