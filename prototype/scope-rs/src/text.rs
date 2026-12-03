//! Text rendering into RGBA images, with the system's TrueType fonts.

use ab_glyph::{Font as _, FontVec, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};

pub struct Font {
    font: FontVec,
    scale: PxScale,
}

impl Font {
    /// The font at `path`, `size` px per em (as pygame/FreeType sizes fonts).
    pub fn load(path: &str, size: f32) -> Result<Font, String> {
        let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let font = FontVec::try_from_vec(data).map_err(|e| format!("{path}: {e}"))?;
        let em = font.units_per_em().unwrap_or(2048.0);
        let scale = PxScale::from(size * font.height_unscaled() / em);
        Ok(Font { font, scale })
    }

    pub fn height(&self) -> u32 {
        let f = self.font.as_scaled(self.scale);
        (f.ascent() - f.descent()).ceil() as u32
    }

    /// (width, height) of `text` in px.
    pub fn size(&self, text: &str) -> (u32, u32) {
        let f = self.font.as_scaled(self.scale);
        let mut x = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let id = f.glyph_id(c);
            if let Some(p) = prev {
                x += f.kern(p, id);
            }
            x += f.h_advance(id);
            prev = Some(id);
        }
        ((x.ceil() as u32).max(1), self.height())
    }

    /// Antialiased `text`: on an opaque `bg`, or with coverage as alpha if `bg` is None.
    pub fn render(&self, text: &str, color: [u8; 3], bg: Option<[u8; 3]>) -> RgbaImage {
        let (w, h) = self.size(text);
        let mut cov = vec![0f32; (w * h) as usize];
        let f = self.font.as_scaled(self.scale);
        let mut x = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let id = f.glyph_id(c);
            if let Some(p) = prev {
                x += f.kern(p, id);
            }
            let glyph = id.with_scale_and_position(self.scale, ab_glyph::point(x, f.ascent()));
            if let Some(outline) = self.font.outline_glyph(glyph) {
                let b = outline.px_bounds();
                outline.draw(|gx, gy, v| {
                    let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        let c = &mut cov[(py as u32 * w + px as u32) as usize];
                        *c = (*c + v).min(1.0);
                    }
                });
            }
            x += f.h_advance(id);
            prev = Some(id);
        }
        RgbaImage::from_fn(w, h, |px, py| {
            let a = cov[(py * w + px) as usize];
            match bg {
                Some(b) => {
                    let mix = |i: usize| (b[i] as f32 + (color[i] as f32 - b[i] as f32) * a).round() as u8;
                    Rgba([mix(0), mix(1), mix(2), 255])
                }
                None => Rgba([color[0], color[1], color[2], (a * 255.0).round() as u8]),
            }
        })
    }
}

/// Scale down to fit `max` px on the longer side (never up).
pub fn fit_within(img: RgbaImage, max: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    if w.max(h) <= max {
        return img;
    }
    let s = max as f32 / w.max(h) as f32;
    resize(&img, ((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1))
}

pub fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    image::imageops::resize(img, w.max(1), h.max(1), image::imageops::FilterType::Triangle)
}

/// Rows bottom first, as GL textures are laid out.
pub fn flipped_bytes(img: &RgbaImage) -> Vec<u8> {
    let row = img.width() as usize * 4;
    img.as_raw().chunks_exact(row).rev().flatten().copied().collect()
}
