//! What the two side tubes show: the waveform (time on x), the spectrum (log frequency on
//! x, level on y, like a swept analyzer), or X-Y views of the stereo pair (a goniometer on
//! the left, a classic L/R Lissajous on the right). Each mode builds a beam trace per tube
//! in screen px and has its own graticule.

use std::sync::Arc;

use image::{Rgba, RgbaImage};
use rustfft::{num_complex::Complex, Fft, FftPlanner};

use crate::audio::{triggered_window, RATE};
use crate::gfx::Rect;
use crate::text::Font;

pub const WINDOW: usize = 1024; // waveform: samples shown per trace (~21 ms at 48 kHz)
pub const XY_POINTS: usize = 2048; // X-Y: samples drawn per frame (~43 ms)
pub const FFT_SIZE: usize = 8192; // spectrum: ~170 ms window, 5.9 Hz bins
pub const SPECTRUM_POINTS: usize = 640;
pub const MAX_POINTS: usize = 2048; // most points in one trace
pub const HISTORY: usize = FFT_SIZE; // samples each frame needs

const F_LO: f32 = 20.0;
const F_HI: f32 = 20000.0;
const DB_RANGE: f32 = 80.0; // 8 divisions of 10 dB below the top line (0 dB)
const TILT: f32 = 3.0; // dB/octave about 1 kHz, so typical music reads roughly level
const DECAY: f32 = 30.0; // dB/s that a spectrum peak falls back
const MARGIN: f32 = 6.0; // px kept clear at the top and bottom of a tube
const XY_GAIN: f32 = 0.5; // of the waveform gain: full scale reaches the edge of the square
const XY_ENERGY: f32 = 0.4; // the figure retraces itself many times a frame; keep it from saturating

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Waveform,
    Spectrum,
    Xy,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Waveform, Mode::Spectrum, Mode::Xy];

    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim() {
            "waveform" => Some(Mode::Waveform),
            "spectrum" => Some(Mode::Spectrum),
            "xy" => Some(Mode::Xy),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        Mode::ALL.iter().position(|&m| m == self).unwrap()
    }
}

/// A frame's traces: points in screen px for each tube, and the beam energy per segment.
pub struct Traces {
    pub tubes: [Vec<[f32; 2]>; 2],
    pub energy: f32,
}

pub struct Scopes {
    panels: [Rect; 2],
    gain: f32,
    intensity: f32,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    norm: f32,              // dB that makes a full-scale sine read 0 dB
    level: [Vec<f32>; 2],   // displayed spectrum (dB) per point, with peak decay
}

fn x_of(f: f32, r: &Rect) -> f32 {
    r[0] + r[2] * (f / F_LO).ln() / (F_HI / F_LO).ln()
}

fn f_of(x: f32) -> f32 {
    F_LO * (F_HI / F_LO).powf(x)
}

impl Scopes {
    pub fn new(panels: [Rect; 2], gain: f32, intensity: f32) -> Scopes {
        let fft = FftPlanner::new().plan_fft_forward(FFT_SIZE);
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT_SIZE as f32).cos())
            .collect();
        let norm = -20.0 * (window.iter().sum::<f32>() / 2.0).log10();
        let floor = vec![-DB_RANGE - 20.0; SPECTRUM_POINTS];
        Scopes { panels, gain, intensity, fft, window, norm, level: [floor.clone(), floor] }
    }

    /// `samples`: the latest HISTORY stereo frames; `keep`: this frame's phosphor retention.
    pub fn traces(&mut self, mode: Mode, samples: &[[f32; 2]], dt: f32, keep: f32) -> Traces {
        match mode {
            Mode::Waveform => self.waveform(samples, keep),
            Mode::Spectrum => self.spectrum(samples, dt, keep),
            Mode::Xy => self.xy(samples, keep),
        }
    }

    fn amp(r: &Rect) -> (f32, f32) {
        (r[1] + r[3] * 0.5, r[3] * 0.5 - MARGIN)
    }

    fn waveform(&self, samples: &[[f32; 2]], keep: f32) -> Traces {
        let tube = |ch: usize| {
            let r = &self.panels[ch];
            let (mid, amp) = Self::amp(r);
            let step = r[2] / (WINDOW - 1) as f32;
            triggered_window(samples, ch, WINDOW)
                .iter()
                .enumerate()
                .map(|(i, s)| [r[0] + step * i as f32, mid - (s * self.gain).clamp(-1.0, 1.0) * amp])
                .collect()
        };
        // A flat trace settles at `intensity` regardless of persistence or segment spacing.
        let step = self.panels[0][2] / (WINDOW - 1) as f32;
        Traces { tubes: [tube(0), tube(1)], energy: self.intensity * step * (1.0 - keep) }
    }

    fn spectrum(&mut self, samples: &[[f32; 2]], dt: f32, keep: f32) -> Traces {
        let n = samples.len();
        let mut tubes: [Vec<[f32; 2]>; 2] = Default::default();
        for ch in 0..2 {
            let mut buf: Vec<Complex<f32>> = (0..FFT_SIZE)
                .map(|i| Complex::new(samples[n - FFT_SIZE + i][ch] * self.window[i], 0.0))
                .collect();
            self.fft.process(&mut buf);
            let power: Vec<f32> = buf[..FFT_SIZE / 2].iter().map(|c| c.norm_sqr()).collect();
            let r = self.panels[ch];
            let bin_hz = RATE as f32 / FFT_SIZE as f32;
            let mut pts = Vec::with_capacity(SPECTRUM_POINTS);
            for i in 0..SPECTRUM_POINTS {
                let u = i as f32 / (SPECTRUM_POINTS - 1) as f32;
                let du = 0.5 / (SPECTRUM_POINTS - 1) as f32;
                let f = f_of(u);
                let (b_lo, b_hi) = (f_of(u - du) / bin_hz, f_of(u + du) / bin_hz);
                let p = if b_hi - b_lo < 1.0 {
                    // fewer than one bin per point (bass): interpolate between bins
                    let b = f / bin_hz;
                    let (i0, t) = (b.floor() as usize, b.fract());
                    power[i0] * (1.0 - t) + power[(i0 + 1).min(power.len() - 1)] * t
                } else {
                    // many bins per point (treble): the strongest
                    let (i0, i1) = (b_lo.ceil() as usize, (b_hi.floor() as usize).min(power.len() - 1));
                    power[i0.min(i1)..=i1].iter().copied().fold(0.0, f32::max)
                };
                let db = 10.0 * (p + 1e-20).log10() + self.norm + TILT * (f / 1000.0).log2();
                let shown = &mut self.level[ch][i];
                *shown = if db > *shown { db } else { (*shown - DECAY * dt).max(db) };
                let y = r[1] + MARGIN + (-*shown / DB_RANGE).clamp(0.0, 1.0) * (r[3] - 2.0 * MARGIN);
                pts.push([x_of(f, &r), y]);
            }
            tubes[ch] = pts;
        }
        let step = self.panels[0][2] / (SPECTRUM_POINTS - 1) as f32;
        Traces { tubes, energy: self.intensity * step * (1.0 - keep) }
    }

    /// Left tube: goniometer (mid up, side across; mono is a vertical line). Right tube:
    /// L on x, R on y. Both in a square centred in the tube.
    fn xy(&self, samples: &[[f32; 2]], keep: f32) -> Traces {
        let recent = &samples[samples.len() - XY_POINTS..];
        let plot = |r: &Rect, f: &dyn Fn([f32; 2]) -> (f32, f32)| -> Vec<[f32; 2]> {
            let (cy, half) = Self::amp(r);
            let cx = r[0] + r[2] * 0.5;
            recent
                .iter()
                .map(|s| {
                    let g = self.gain * XY_GAIN;
                    let (x, y) = f([s[0] * g, s[1] * g]);
                    [cx + x.clamp(-1.0, 1.0) * half, cy - y.clamp(-1.0, 1.0) * half]
                })
                .collect()
        };
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let gonio = plot(&self.panels[0], &|[l, r]| ((r - l) * s, (l + r) * s));
        let lissajous = plot(&self.panels[1], &|[l, r]| (l, r));
        // Light per unit length matches a flat waveform trace, so quiet passages shrink to a
        // faint dot instead of piling every sample into one blinding spot.
        let mean = |t: &Vec<[f32; 2]>| {
            t.windows(2).map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt()).sum::<f32>()
                / (t.len() - 1) as f32
        };
        let seg = (mean(&gonio) + mean(&lissajous)) * 0.5;
        Traces { tubes: [gonio, lissajous], energy: XY_ENERGY * self.intensity * seg * (1.0 - keep) }
    }
}

// ---------------------------------------------------------------------------- graticules
// Static layer per mode: graticule in the red channel, labels in green (sampled through
// the tube's warp in the composite pass).

struct Canvas {
    img: RgbaImage,
}

impl Canvas {
    fn put(&mut self, x: i64, y: i64, v: u8) {
        let (w, h) = self.img.dimensions();
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            let p = &mut self.img.get_pixel_mut(x as u32, y as u32)[0];
            *p = (*p).max(v);
        }
    }

    fn vline(&mut self, x: i64, y0: i64, y1: i64, v: u8) {
        for y in y0..=y1 {
            self.put(x, y, v);
        }
    }

    fn hline(&mut self, y: i64, x0: i64, x1: i64, v: u8) {
        for x in x0..=x1 {
            self.put(x, y, v);
        }
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32), v: u8) {
        let n = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as i64;
        for i in 0..=n {
            let t = i as f32 / n.max(1) as f32;
            self.put((a.0 + (b.0 - a.0) * t).round() as i64, (a.1 + (b.1 - a.1) * t).round() as i64, v);
        }
    }

    fn label(&mut self, text: &str, font: &Font, x: i64, y: i64, centred: bool) {
        let t = font.render(text, [0, 255, 0], None);
        let x = if centred { x - t.width() as i64 / 2 } else { x };
        let (w, h) = self.img.dimensions();
        for (tx, ty, px) in t.enumerate_pixels() {
            let (px_x, px_y) = (x + tx as i64, y + ty as i64);
            if px_x >= 0 && px_y >= 0 && px_x < w as i64 && px_y < h as i64 {
                let g = &mut self.img.get_pixel_mut(px_x as u32, px_y as u32)[1];
                *g = (*g).max(px[3]);
            }
        }
    }

    /// The waveform grid: 10 x 8 divisions, brighter centre axes with minor ticks.
    fn grid(&mut self, r: &Rect) {
        let (x0, y0, pw, ph) = (r[0] as i64, r[1] as i64, r[2] as i64, r[3] as i64);
        for i in 1..10 {
            self.vline(x0 + pw * i / 10, y0, y0 + ph, if i == 5 { 255 } else { 150 });
        }
        for i in 1..8 {
            self.hline(y0 + ph * i / 8, x0, x0 + pw, if i == 4 { 255 } else { 150 });
        }
        let (cx, cy) = (x0 + pw / 2, y0 + ph / 2);
        for i in (1..50).filter(|i| i % 5 != 0) {
            self.vline(x0 + pw * i / 50, cy - 4, cy + 4, 220); // 5 per division
        }
        for i in (1..40).filter(|i| i % 5 != 0) {
            self.hline(y0 + ph * i / 40, cx - 4, cx + 4, 220);
        }
    }
}

pub fn overlay(mode: Mode, w: u32, h: u32, panels: &[Rect; 2], font: &Font, small: &Font) -> RgbaImage {
    let mut c = Canvas { img: RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255])) };
    for (k, r) in panels.iter().enumerate() {
        let (x0, y0, pw, ph) = (r[0] as i64, r[1] as i64, r[2] as i64, r[3] as i64);
        match mode {
            Mode::Waveform => {
                c.grid(r);
                c.label(["L", "R"][k], font, x0 + 24, y0 + 18, false);
            }
            Mode::Spectrum => {
                // Log frequency: a line at every 1-9 multiple, brighter at the decades.
                for decade in [10.0, 100.0, 1000.0, 10000.0] {
                    for m in 1..10 {
                        let f = decade * m as f32;
                        if (F_LO..=F_HI).contains(&f) {
                            c.vline(x_of(f, r).round() as i64, y0, y0 + ph, if m == 1 { 255 } else { 110 });
                        }
                    }
                }
                // 10 dB per division below 0 dB at the top.
                let top = y0 as f32 + MARGIN;
                let span = ph as f32 - 2.0 * MARGIN;
                for i in 0..=8 {
                    c.hline((top + span * i as f32 / 8.0).round() as i64, x0, x0 + pw, if i == 0 { 255 } else { 150 });
                }
                for (f, t) in [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
                    c.label(t, small, x_of(f, r).round() as i64, y0 + ph - 24, true);
                }
                for (i, t) in [(2, "-20"), (4, "-40"), (6, "-60")] {
                    c.label(t, small, x0 + pw - 40, (top + span * i as f32 / 8.0).round() as i64 + 2, false);
                }
                c.label(["L", "R"][k], font, x0 + 24, y0 + 18, false);
            }
            Mode::Xy => {
                let (cx, cy) = ((r[0] + r[2] * 0.5) as f32, (r[1] + r[3] * 0.5) as f32);
                let half = r[3] * 0.5 - MARGIN;
                let (sx0, sx1, sy0, sy1) = (cx - half, cx + half, cy - half, cy + half);
                c.line((sx0, sy0), (sx1, sy0), 150);
                c.line((sx0, sy1), (sx1, sy1), 150);
                c.line((sx0, sy0), (sx0, sy1), 150);
                c.line((sx1, sy0), (sx1, sy1), 150);
                c.line((cx, sy0), (cx, sy1), 255);
                c.line((sx0, cy), (sx1, cy), 255);
                for i in (1..40).filter(|i| i % 5 != 0) {
                    let d = -half + 2.0 * half * i as f32 / 40.0;
                    c.line((cx + d, cy - 4.0), (cx + d, cy + 4.0), 220);
                    c.line((cx - 4.0, cy + d), (cx + 4.0, cy + d), 220);
                }
                if k == 0 {
                    // goniometer: the L and R axes run on the diagonals
                    c.line((sx0, sy0), (sx1, sy1), 120);
                    c.line((sx1, sy0), (sx0, sy1), 120);
                    c.label("L", small, (sx0 + 10.0) as i64, (sy0 + 6.0) as i64, false);
                    c.label("R", small, (sx1 - 22.0) as i64, (sy0 + 6.0) as i64, false);
                    c.label("M/S", font, x0 + 24, y0 + 18, false);
                } else {
                    c.label("R", small, (cx + 8.0) as i64, (sy0 + 4.0) as i64, false);
                    c.label("L", small, (sx1 - 20.0) as i64, (cy + 6.0) as i64, false);
                    c.label("X-Y", font, x0 + 24, y0 + 18, false);
                }
            }
        }
    }
    c.img
}
