//! Stream Deck controls for Xanadu.
//!
//! A 3 x 3 block of keys shows the album art as one picture (with no cover, the XANADU logo
//! across its middle row, as on the scope); the remaining keys drive whichever source is
//! active: AirPlay or Bluetooth (see sources.rs). Keys are only redrawn when what they show
//! changes. Volume goes to the source device itself, so the phone's slider stays in sync;
//! with no source connected the volume keys do nothing, so the Pi's own output stays at 0 dB.
//!
//! The scope key cycles the scope's side tubes through waveform, spectrum, X-Y and VU; the
//! choice is kept in ~/.local/state, which survives reboots on the appliance.
//!
//! Layout (15-key Stream Deck, 5 x 3):
//!
//!     [ art ][ art ][ art ][ vol - ][ vol + ]
//!     [ art ][ art ][ art ][ prev  ][ next  ]
//!     [ art ][ art ][ art ][ play  ][ scope ]

use std::collections::HashMap;
use std::f32::consts::PI;
use std::time::{Duration, Instant};

use ab_glyph::{Font, FontVec, OutlineCurve, ScaleFont};
use elgato_streamdeck::{list_devices, new_hidapi, refresh_device_list, StreamDeck, StreamDeckError, StreamDeckInput};
use image::{imageops, DynamicImage, RgbImage};
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};

use xanadu_controls::sources::{describe, Command, Sources};
use xanadu_controls::state::{next_scope_mode, scope_colour, scope_mode};

const REFRESH: Duration = Duration::from_millis(500); // between state polls
const ART_GAP: u32 = 25; // px of picture hidden behind the bezel between keys, so the art lines up
const BG: [u8; 3] = [2, 8, 4]; // scope palette
const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";
const LOGO_FONT: &str = "/usr/share/fonts/truetype/freefont/FreeMonoBold.ttf"; // the scope's logo face
const LOGO: [&str; 3] = ["XA", "NA", "DU"]; // two letters per key across the art block's middle row

const COLS: u8 = 5;
const VOL_DOWN: u8 = 3;
const VOL_UP: u8 = 4;
const PREV: u8 = 8;
const NEXT: u8 = 9;
const PLAY: u8 = 13;
const SCOPE: u8 = 14;
const ART_KEYS: [u8; 9] = [0, 1, 2, COLS, COLS + 1, COLS + 2, 2 * COLS, 2 * COLS + 1, 2 * COLS + 2]; // row-major

// --- drawing ---------------------------------------------------------------------------

type Rgb = [u8; 3];

fn paint(c: Rgb) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c[0], c[1], c[2], 255));
    p.anti_alias = true;
    p
}

struct Canvas {
    pix: Pixmap,
    w: f32,
    h: f32,
}

impl Canvas {
    fn new(size: (u32, u32)) -> Canvas {
        let mut pix = Pixmap::new(size.0, size.1).unwrap();
        pix.fill(Color::from_rgba8(BG[0], BG[1], BG[2], 255));
        Canvas { pix, w: size.0 as f32, h: size.1 as f32 }
    }

    fn polygon(&mut self, pts: &[(f32, f32)], c: Rgb) {
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        pb.close();
        if let Some(path) = pb.finish() {
            self.pix.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb) {
        if let Some(r) = Rect::from_ltrb(x0, y0, x1 + 1.0, y1 + 1.0) {
            self.pix.fill_rect(r, &paint(c), Transform::identity(), None);
        }
    }

    fn line(&mut self, pts: &[(f32, f32)], width: f32, c: Rgb) {
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        let stroke = Stroke { width, line_cap: LineCap::Butt, line_join: LineJoin::Round, ..Default::default() };
        if let Some(path) = pb.finish() {
            self.pix.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
        }
    }

    /// Text anchored like PIL's: horizontally centred on x; vertically "m" (middle of
    /// ascender and descender) or "b" (descender) at y. With an outline, the glyphs are
    /// filled with `fill` and stroked `outline` px wide on each side in `c`.
    fn text(&mut self, font: Option<&FontVec>, size: f32, s: &str, x: f32, y: f32, bottom: bool, c: Rgb, outline: Option<(f32, Rgb)>) {
        let Some(font) = font else { return };
        let Some(path) = text_path(font, size, s, x, y, bottom) else { return };
        match outline {
            None => self.pix.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None),
            Some((width, fill)) => {
                let stroke = Stroke { width: 2.0 * width, line_join: LineJoin::Round, ..Default::default() };
                self.pix.stroke_path(&path, &paint(c), &stroke, Transform::identity(), None);
                self.pix.fill_path(&path, &paint(fill), FillRule::Winding, Transform::identity(), None);
            }
        }
    }

    fn image(self) -> RgbImage {
        let (w, h) = (self.pix.width(), self.pix.height());
        let rgb = self.pix.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        RgbImage::from_raw(w, h, rgb).unwrap()
    }
}

/// The outline of `s` at PIL's font size `size` (pixels per em), placed as Canvas::text says.
fn text_path(font: &FontVec, size: f32, s: &str, x: f32, y: f32, bottom: bool) -> Option<tiny_skia::Path> {
    let px = size * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0);
    let sf = font.as_scaled(px);
    let ids: Vec<_> = s.chars().map(|ch| font.glyph_id(ch)).collect();
    let mut width = 0.0;
    for (i, id) in ids.iter().enumerate() {
        width += sf.h_advance(*id) + ids.get(i + 1).map_or(0.0, |n| sf.kern(*id, *n));
    }
    let baseline = if bottom { y + sf.descent() } else { y + (sf.ascent() + sf.descent()) / 2.0 };
    let (kx, ky) = (sf.h_scale_factor(), sf.v_scale_factor());
    let mut pb = PathBuilder::new();
    let mut pen = x - width / 2.0;
    for (i, id) in ids.iter().enumerate() {
        if let Some(outline) = font.outline(*id) {
            let at = |p: ab_glyph::Point| (pen + p.x * kx, baseline - p.y * ky);
            let mut end: Option<ab_glyph::Point> = None;
            for curve in &outline.curves {
                let (start, last) = match curve {
                    OutlineCurve::Line(a, b) => (*a, *b),
                    OutlineCurve::Quad(a, _, b) => (*a, *b),
                    OutlineCurve::Cubic(a, _, _, b) => (*a, *b),
                };
                if end != Some(start) {
                    if end.is_some() {
                        pb.close();
                    }
                    let (sx, sy) = at(start);
                    pb.move_to(sx, sy);
                }
                match curve {
                    OutlineCurve::Line(_, b) => {
                        let (bx, by) = at(*b);
                        pb.line_to(bx, by);
                    }
                    OutlineCurve::Quad(_, c, b) => {
                        let ((cx, cy), (bx, by)) = (at(*c), at(*b));
                        pb.quad_to(cx, cy, bx, by);
                    }
                    OutlineCurve::Cubic(_, c1, c2, b) => {
                        let ((c1x, c1y), (c2x, c2y), (bx, by)) = (at(*c1), at(*c2), at(*b));
                        pb.cubic_to(c1x, c1y, c2x, c2y, bx, by);
                    }
                }
                end = Some(last);
            }
            if end.is_some() {
                pb.close();
            }
        }
        pen += sf.h_advance(*id) + ids.get(i + 1).map_or(0.0, |n| sf.kern(*id, *n));
    }
    pb.finish()
}

struct Fonts {
    label: Option<FontVec>,
    logo: Option<FontVec>,
}

impl Fonts {
    fn load() -> Fonts {
        let load = |path: &str| {
            let font = std::fs::read(path).ok().and_then(|b| FontVec::try_from_vec(b).ok());
            if font.is_none() {
                eprintln!("no font {path}");
            }
            font
        };
        Fonts { label: load(FONT), logo: load(LOGO_FONT) }
    }
}

fn blank(size: (u32, u32)) -> RgbImage {
    Canvas::new(size).image()
}

fn draw_icon(size: (u32, u32), kind: &str, c: Rgb) -> RgbImage {
    let mut cv = Canvas::new(size);
    let (cx, cy, s) = (cv.w / 2.0, cv.h / 2.0, cv.w * 0.2);
    match kind {
        "play" => cv.polygon(&[(cx - s * 0.8, cy - s), (cx - s * 0.8, cy + s), (cx + s, cy)], c),
        "pause" => {
            cv.rect(cx - s, cy - s, cx - s * 0.3, cy + s, c);
            cv.rect(cx + s * 0.3, cy - s, cx + s, cy + s, c);
        }
        _ => {
            // next, or mirrored for prev
            cv.polygon(&[(cx - s, cy - s), (cx - s, cy + s), (cx + s * 0.6, cy)], c);
            cv.rect(cx + s * 0.6, cy - s, cx + s, cy + s, c);
        }
    }
    let img = cv.image();
    if kind == "prev" {
        imageops::flip_horizontal(&img)
    } else {
        img
    }
}

fn draw_text(size: (u32, u32), fonts: &Fonts, big: &str, small: &str, c: Rgb) -> RgbImage {
    let mut cv = Canvas::new(size);
    let (w, h) = (cv.w, cv.h);
    let f = fonts.label.as_ref();
    cv.text(f, (h * 0.36).floor(), big, w / 2.0, h / 2.0 - 6.0, false, c, None);
    cv.text(f, (h * 0.16).floor(), small, w / 2.0, h - 6.0, true, c, None);
    cv.image()
}

/// A tiny trace of what the scope is showing, over the mode's name.
fn draw_scope_mode(size: (u32, u32), fonts: &Fonts, mode: &str, c: Rgb) -> RgbImage {
    let mut cv = Canvas::new(size);
    let (w, h) = (cv.w, cv.h);
    let (x0, x1, y0, y1) = (w * 0.14, w * 0.86, h * 0.14, h * 0.66);
    let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
    let n = 80;
    let u = |i: usize| i as f32 / n as f32;
    let (pts, label): (Vec<(f32, f32)>, &str) = match mode {
        "waveform" => (
            (0..=n).map(|i| (x0 + (x1 - x0) * u(i), cy - ry * (0.7 * (u(i) * 4.0 * PI).sin() + 0.25 * (u(i) * 12.0 * PI).sin()))).collect(),
            "WAVE",
        ),
        "spectrum" => {
            let level = |u: f32| 0.9 * (-((u - 0.25) / 0.08).powi(2)).exp() + 0.55 * (-((u - 0.5) / 0.05).powi(2)).exp() + 0.35 * (1.0 - u);
            ((0..=n).map(|i| (x0 + (x1 - x0) * u(i), y1 - (y1 - y0) * level(u(i)).min(1.0))).collect(), "SPECTRUM")
        }
        "xy" => (
            (0..=n).map(|i| u(i) * 2.0 * PI).map(|t| (cx + rx * 0.8 * (3.0 * t).sin(), cy - ry * 0.95 * (2.0 * t).sin())).collect(),
            "X-Y",
        ),
        "chladni" => {
            // a plate's edge with a sand figure: a diamond and a ring
            let s = ry * 0.95;
            cv.line(&[(cx - s, cy - s), (cx + s, cy - s), (cx + s, cy + s), (cx - s, cy + s), (cx - s, cy - s)], 1.0, c);
            cv.line(&[(cx, cy - s), (cx + s, cy), (cx, cy + s), (cx - s, cy), (cx, cy - s)], 2.0, c);
            ((0..=n).map(|i| u(i) * 2.0 * PI).map(|t| (cx + s * 0.45 * t.cos(), cy - s * 0.45 * t.sin())).collect(), "CHLADNI")
        }
        _ => {
            // a meter: scale arc and needle from a pivot below
            let (px, py, r) = (cx, y1 + ry * 0.4, ry * 1.5);
            let arc: Vec<_> = (0..=n).map(|i| (-48.0 + 96.0 * u(i)).to_radians()).map(|a| (px + r * a.sin(), py - r * a.cos())).collect();
            cv.line(&arc, 2.0, c);
            let a = 20f32.to_radians();
            (vec![(px + r * 0.3 * a.sin(), py - r * 0.3 * a.cos()), (px + r * 1.05 * a.sin(), py - r * 1.05 * a.cos())], "VU")
        }
    };
    cv.line(&pts, 2.0, c);
    cv.text(fonts.label.as_ref(), (h * 0.16).floor(), label, w / 2.0, h - 6.0, true, c, None);
    cv.image()
}

/// Two letters of the logo, outlined like the scope's vector drawing of it.
fn draw_logo(size: (u32, u32), fonts: &Fonts, letters: &str, c: Rgb) -> RgbImage {
    let mut cv = Canvas::new(size);
    let (w, h) = (cv.w, cv.h);
    let stroke = (size.1 / 36).max(1) as f32;
    cv.text(fonts.logo.as_ref(), (h * 0.62).floor(), letters, w / 2.0, h / 2.0, false, c, Some((stroke, BG)));
    cv.image()
}

/// Split the cover into 9 key images, skipping the strips hidden behind the bezels.
fn art_tiles(size: (u32, u32), path: &str) -> Option<Vec<RgbImage>> {
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default(); // covers come from any AirPlay sender: cap them
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let art = reader.decode().map_err(|e| eprintln!("cover {path}: {e}")).ok()?;
    let (w, h) = size;
    let canvas = art.resize_to_fill(3 * w + 2 * ART_GAP, 3 * h + 2 * ART_GAP, imageops::FilterType::CatmullRom).to_rgb8();
    let mut tiles = Vec::with_capacity(9);
    for r in 0..3 {
        for c in 0..3 {
            tiles.push(imageops::crop_imm(&canvas, c * (w + ART_GAP), r * (h + ART_GAP), w, h).to_image());
        }
    }
    Some(tiles)
}

// --- controller ------------------------------------------------------------------------

struct Controller<'a> {
    deck: &'a StreamDeck,
    size: (u32, u32),
    fonts: &'a Fonts,
    sources: &'a mut Sources,
    shown: HashMap<u8, String>,                   // key -> description of what's drawn there
    tiles: (Option<String>, Option<Vec<RgbImage>>), // (art path, tiles) for the current cover
    live: bool,                                   // a source is connected (volume keys go to it)
}

impl Controller<'_> {
    fn on_key(&mut self, key: u8) {
        let result = match key {
            PREV => self.sources.command(Command::Previous),
            PLAY => self.sources.command(Command::PlayPause),
            NEXT => self.sources.command(Command::Next),
            VOL_DOWN | VOL_UP if self.live => self.sources.change_volume(key == VOL_UP), // no source: leave the Pi's output alone
            SCOPE => {
                if let Err(e) = next_scope_mode() {
                    eprintln!("scope mode: {e}");
                }
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = result {
            println!("key {key}: {}", describe(&e)); // e.g. no AirPlay client connected
        }
    }

    fn set(&mut self, key: u8, desc: String, render: impl FnOnce() -> RgbImage) -> Result<(), StreamDeckError> {
        if self.shown.get(&key) == Some(&desc) {
            return Ok(());
        }
        self.deck.set_button_image(key, DynamicImage::ImageRgb8(render()))?;
        self.shown.insert(key, desc);
        Ok(())
    }

    fn refresh(&mut self) -> Result<(), StreamDeckError> {
        let st = self.sources.pick();
        let (status, art) = st.clone().map_or(("stopped".to_string(), None), |s| (s.status, s.art));
        self.live = st.is_some() && status != "stopped";
        let fg = scope_colour();
        let dim = fg.map(|c| (c as u16 * 2 / 5) as u8);
        let color = if self.live { fg } else { dim };
        let (size, fonts) = (self.size, self.fonts);

        self.set(PREV, format!("prev {color:?}"), || draw_icon(size, "prev", color))?;
        let play = if status == "playing" { "pause" } else { "play" };
        self.set(PLAY, format!("{play} {color:?}"), || draw_icon(size, play, color))?;
        self.set(NEXT, format!("next {color:?}"), || draw_icon(size, "next", color))?;
        let mode = scope_mode();
        self.set(SCOPE, format!("scope {mode} {fg:?}"), || draw_scope_mode(size, fonts, mode, fg))?;
        self.set(VOL_DOWN, format!("vol- {color:?}"), || draw_text(size, fonts, "\u{2212}", "VOL", color))?;
        self.set(VOL_UP, format!("vol+ {color:?}"), || draw_text(size, fonts, "+", "VOL", color))?;

        if self.tiles.0 != art {
            let tiles = art.as_deref().and_then(|a| art_tiles(size, a));
            self.tiles = (art.clone(), tiles);
        }
        let tiles = self.tiles.1.clone();
        for (i, key) in ART_KEYS.iter().enumerate() {
            match &tiles {
                Some(t) => self.set(*key, format!("art {art:?} {i}"), || t[i].clone())?,
                // no cover: the logo across the middle row
                None if (3..=5).contains(&i) => self.set(*key, format!("logo {i} {fg:?}"), || draw_logo(size, fonts, LOGO[i - 3], fg))?,
                None => self.set(*key, "blank".into(), || blank(size))?,
            }
        }
        self.deck.flush()
    }
}

fn run(deck: &StreamDeck, fonts: &Fonts, sources: &mut Sources) -> Result<(), StreamDeckError> {
    deck.reset()?;
    deck.set_brightness(70)?;
    let size = deck.kind().key_image_format().size;
    let size = (size.0 as u32, size.1 as u32);
    let mut ui = Controller { deck, size, fonts, sources, shown: HashMap::new(), tiles: (None, None), live: false };
    let mut held = vec![false; deck.kind().key_count() as usize];
    let mut due = Instant::now();
    loop {
        if Instant::now() >= due {
            ui.refresh()?;
            due = Instant::now() + REFRESH;
        }
        if let StreamDeckInput::ButtonStateChange(states) = deck.read_input(Some(due.saturating_duration_since(Instant::now())))? {
            for (key, &down) in states.iter().enumerate() {
                if down && !held.get(key).copied().unwrap_or(false) {
                    ui.on_key(key as u8);
                    due = Instant::now(); // show the result straight away
                }
            }
            held = states;
        }
    }
}

/// Writes every kind of key image to `dir` as PNGs, for checking the drawing without a deck.
fn render(dir: &str, fonts: &Fonts, art: Option<&str>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let size = (72, 72); // the 15-key decks'
    let (fg, dim) = (scope_colour(), scope_colour().map(|c| (c as u16 * 2 / 5) as u8));
    let mut keys: Vec<(String, RgbImage)> = vec![
        ("play".into(), draw_icon(size, "play", fg)),
        ("pause".into(), draw_icon(size, "pause", fg)),
        ("next".into(), draw_icon(size, "next", fg)),
        ("prev-dim".into(), draw_icon(size, "prev", dim)),
        ("vol-down".into(), draw_text(size, fonts, "\u{2212}", "VOL", fg)),
        ("vol-up".into(), draw_text(size, fonts, "+", "VOL", fg)),
    ];
    for mode in xanadu_controls::state::SCOPE_MODES {
        keys.push((format!("scope-{mode}"), draw_scope_mode(size, fonts, mode, fg)));
    }
    for (i, letters) in LOGO.iter().enumerate() {
        keys.push((format!("logo-{i}"), draw_logo(size, fonts, letters, fg)));
    }
    for (i, tile) in art.and_then(|a| art_tiles(size, a)).into_iter().flatten().enumerate() {
        keys.push((format!("art-{i}"), tile));
    }
    for (name, img) in keys {
        img.save(format!("{dir}/{name}.png")).map_err(std::io::Error::other)?;
    }
    Ok(())
}

fn main() {
    let fonts = Fonts::load();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, dir, rest @ ..] = args.as_slice() {
        if flag == "--render" {
            if let Err(e) = render(dir, &fonts, rest.first().map(String::as_str)) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            return;
        }
    }
    let mut sources = Sources::connect();
    let mut hid = match new_hidapi() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("hidapi: {e}");
            std::process::exit(1);
        }
    };
    loop {
        let _ = refresh_device_list(&mut hid);
        let Some((kind, serial)) = list_devices(&hid).into_iter().next() else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        match StreamDeck::connect(&hid, kind, &serial) {
            Ok(deck) => {
                println!("connected: {kind:?} ({} keys)", kind.key_count());
                if let Err(e) = run(&deck, &fonts, &mut sources) {
                    println!("deck lost: {e}");
                }
            }
            Err(e) => println!("deck: {e}"),
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
