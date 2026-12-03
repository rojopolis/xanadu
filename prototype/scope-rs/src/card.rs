//! What the vector tube shows: a track's cover and title, the idle logo, OTA progress.

use image::RgbaImage;

use crate::text::{fit_within, resize, Font};
use crate::trace::{beam_path, trace, translate, Path, Stroke};

pub const ART_MAX: u32 = 1024; // cover art is downscaled to fit this before tracing
pub const MARQUEE_HEIGHT: f32 = 0.7; // a scrolling title is this fraction of the strip's height

const MONO: &str = "/usr/share/fonts/truetype/freefont/FreeMonoBold.ttf"; // fonts-freefont-ttf
const SANS: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"; // fonts-dejavu-core

pub struct Fonts {
    pub label: Font, // graticule labels
    pub small: Font, // graticule scale numbers
    pub logo: Font,  // the idle "XANADU"
    pub title: Font, // track titles and update status
}

impl Fonts {
    pub fn load() -> Result<Fonts, String> {
        Ok(Fonts {
            label: Font::load(MONO, 20.0)?,
            small: Font::load(MONO, 15.0)?,
            logo: Font::load(MONO, 72.0)?,
            title: Font::load(SANS, 64.0)?,
        })
    }
}

/// A title too long for the strip: one loop of text plus a gap, as a bitmap and a beam path
/// (both in display px, text starting at x = 0).
pub struct Marquee {
    pub image: RgbaImage,
    pub path: Path,
    pub loop_w: f32,
}

pub struct Card {
    pub image: Option<RgbaImage>, // cover and title, transparent where the tube shows through
    pub path: Option<Path>,       // the same layout traced, in card px
    pub marquee: Option<Marquee>,
}

/// White on black, capped like a cover, for tracing.
fn text_mask(text: &str, font: &Font) -> RgbaImage {
    fit_within(font.render(text, [255, 255, 255], Some([0, 0, 0])), ART_MAX)
}

/// `text` traced into strokes fitted and centred in a w x h box.
pub fn text_strokes(text: &str, font: &Font, w: f32, h: f32) -> Vec<Stroke> {
    let (tw, th) = font.size(text);
    trace(&text_mask(text, font), w, h, 4, tw.max(th) as f32, Some(&[110.0]))
}

/// Whether the title fits the strip at >= 45% of full height (otherwise it scrolls).
fn title_fits(title: &str, font: &Font, box_w: f32, box_h: f32) -> bool {
    font.size(title).0 as f32 <= box_w * font.height() as f32 / box_h / 0.45
}

fn build_marquee(title: &str, font: &Font, width: f32, strip: u32) -> Option<Marquee> {
    let text = font.render(title, [235, 240, 236], None);
    let (w, h) = text.dimensions();
    let scale = strip as f32 * MARQUEE_HEIGHT / h as f32;
    let (tw, th) = ((w as f32 * scale).round() as u32, (h as f32 * scale).round() as u32);
    let loop_w = tw + (width * 0.35).round() as u32;
    let mut image = RgbaImage::new(loop_w, strip);
    image::imageops::overlay(&mut image, &resize(&text, tw, th), 0, ((strip - th) / 2) as i64);
    let strokes = trace(&text_mask(title, font), tw as f32, strip as f32, 4, w.max(h) as f32, Some(&[110.0]));
    let path = beam_path(vec![], strokes)?;
    Some(Marquee { image, path, loop_w: loop_w as f32 })
}

/// Lay out a track for the vector tube (size x size px): cover above, title below.
pub fn build_card(art: Option<&RgbaImage>, title: Option<&str>, size: u32, font: &Font) -> Card {
    let (w, h) = (size, size);
    let strip = if title.is_some() { (h as f32 * 0.13).round() as u32 } else { 0 };
    let art_h = h - strip - if title.is_some() { (h as f32 * 0.03).round() as u32 } else { 0 };
    let mut card = RgbaImage::new(w, h);
    let (mut art_strokes, mut title_strokes, mut marquee) = (Vec::new(), Vec::new(), None);
    if let Some(art) = art {
        let (aw, ah) = art.dimensions();
        let s = (w as f32 / aw as f32).min(art_h as f32 / ah as f32);
        let img = resize(art, ((aw as f32 * s).round() as u32).max(1), ((ah as f32 * s).round() as u32).max(1));
        let (x, y) = ((w - img.width()) / 2, (art_h.saturating_sub(img.height())) / 2);
        image::imageops::overlay(&mut card, &img, x as i64, y as i64);
        art_strokes = trace(art, w as f32, art_h as f32, 4, 320.0, None);
    }
    if let Some(title) = title {
        if !title_fits(title, font, w as f32, strip as f32) {
            marquee = build_marquee(title, font, w as f32, strip);
        } else {
            let text = font.render(title, [235, 240, 236], None);
            let (tw, th) = text.dimensions();
            let s = (w as f32 / tw as f32).min(strip as f32 / th as f32);
            let img = resize(&text, ((tw as f32 * s).round() as u32).max(1), ((th as f32 * s).round() as u32).max(1));
            let (x, y) = ((w - img.width()) / 2, h - strip + (strip.saturating_sub(img.height())) / 2);
            image::imageops::overlay(&mut card, &img, x as i64, y as i64);
            let traced = trace(&text_mask(title, font), w as f32, strip as f32, 4, tw.max(th) as f32, Some(&[110.0]));
            title_strokes = translate(traced, 0.0, (h - strip) as f32);
        }
    }
    Card { image: Some(card), path: beam_path(art_strokes, title_strokes), marquee }
}

/// The idle picture: the name, traced like any cover.
pub fn idle_path(fonts: &Fonts, box_px: f32) -> Option<Path> {
    beam_path(trace(&logo(fonts), box_px, box_px, 4, 320.0, None), vec![])
}

fn logo(fonts: &Fonts) -> RgbaImage {
    text_mask("XANADU", &fonts.logo)
}

/// During an update the logo moves up to make room for the status (see update_path()).
pub fn update_logo(fonts: &Fonts, box_px: f32) -> Vec<Stroke> {
    translate(trace(&logo(fonts), box_px, box_px * 0.3, 4, 320.0, None), 0.0, box_px * 0.2)
}

/// Beam path for the idle tube during an OTA update: logo, a status line, a progress bar.
pub fn update_path(logo: &[Stroke], status: &serde_json::Value, font: &Font, b: f32) -> Option<Path> {
    let label = match status.get("state").and_then(|s| s.as_str()) {
        Some("downloading") => "DOWNLOADING",
        Some("installing") => "INSTALLING",
        Some("installed") => "RESTARTING SOON",
        Some("loading") => "LOADING",
        _ => "UPDATING",
    };
    let version = status.get("version").and_then(|v| v.as_str()).unwrap_or("");
    let text = format!("{label} {version}").trim().to_string();
    let (tw, th) = font.size(&text);
    let traced = trace(&text_mask(&text, font), b * 0.8, b * 0.08, 4, tw.max(th) as f32, Some(&[110.0]));
    let mut strokes = logo.to_vec();
    strokes.extend(translate(traced, b * 0.1, b * 0.58));

    let (x0, x1, y0, y1) = (b * 0.12, b * 0.88, b * 0.72, b * 0.77);
    strokes.push(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]);
    let progress = status.get("progress").and_then(|p| p.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
    let fill = x0 + (x1 - x0) * progress;
    if fill > x0 + 2.0 {
        let mut y = y0 + 3.0;
        let mut i = 0;
        while y < y1 - 2.0 {
            // back-and-forth hatching
            let row = if i % 2 == 1 { vec![[fill, y], [x0 + 2.0, y]] } else { vec![[x0 + 2.0, y], [fill, y]] };
            strokes.push(row);
            y += 3.0;
            i += 1;
        }
    }
    beam_path(vec![], strokes)
}
