//! What the two side tubes show: the waveform (time on x), the spectrum (log frequency on
//! x, level on y, like a swept analyzer), X-Y views of the stereo pair (a goniometer on
//! the left, a classic L/R Lissajous on the right), a VU meter per channel (the scale
//! printed on the glass, the needle drawn by the beam), or a Chladni plate per channel (the
//! sand figure of the mode the music's pitch would ring). Each mode builds a beam trace per
//! tube in screen px and has its own graticule.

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
// VU meter: 0 VU is -14 dBFS RMS and sits at 70.8% of full deflection (+3 VU at 100%), as
// on a real meter's scale. The needle is a damped spring: ~300 ms to reach a step, with a
// slight overshoot.
const VU_REF: f32 = 0.2; // RMS at 0 VU
const VU_SWEEP: f32 = 48.0; // degrees either side of upright
const VU_OMEGA: f32 = 20.0;
const VU_DAMPING: f32 = 0.8;
const VU_PIN: f32 = 1.06; // the needle stops here (just past +3)
const NEEDLE_POINTS: usize = 64;
const XY_GAIN: f32 = 0.5; // of the waveform gain: full scale reaches the edge of the square
const XY_ENERGY: f32 = 0.4; // the figure retraces itself many times a frame; keep it from saturating
// Chladni: a square plate's modes ring at frequencies in proportion to n² + m², so the
// strongest pitch picks the mode that would ring at that note, the lowest (1, 2) at 80 Hz.
const PLATE_GRID: usize = 64;
const PLATE_BASE: f32 = 80.0; // Hz for the lowest mode
const PLATE_F: (f32, f32) = (60.0, 2500.0); // Hz searched for the strongest pitch
const PLATE_PITCH_TAU: f32 = 0.12; // s to follow a change of pitch
const PLATE_SAND_TAU: f32 = 0.15; // s for the sand to flow into a new figure
const PLATE_LEVEL_TAU: f32 = 0.08; // s for the brightness to follow the level
const PLATE_POINTS: usize = 2000; // points per tube (both tubes must have as many)
const PLATE_JITTER: f32 = 2.5; // px the sand dances at full level

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Waveform,
    Spectrum,
    Xy,
    Vu,
    Chladni,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Waveform, Mode::Spectrum, Mode::Xy, Mode::Vu, Mode::Chladni];

    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim() {
            "waveform" => Some(Mode::Waveform),
            "spectrum" => Some(Mode::Spectrum),
            "xy" => Some(Mode::Xy),
            "vu" => Some(Mode::Vu),
            "chladni" => Some(Mode::Chladni),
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
    needle: [(f32, f32); 2], // VU needles: deflection (0-1, +3 VU = 1) and speed
    plates: [Plate; 2],
}

/// One tube's Chladni plate: the followed pitch and level, and the sand's field.
struct Plate {
    pitch: f32, // log2 Hz
    level: f32, // 0-1
    field: Vec<f32>,
    seed: u32,
}

/// Plate modes (n, m, ±), lowest first.
fn plate_modes() -> Vec<(f32, f32, f32)> {
    let mut modes = Vec::new();
    for n in 1..8 {
        for m in n + 1..11 {
            for s in [1.0, -1.0] {
                modes.push((n as f32, m as f32, s));
            }
        }
    }
    modes.sort_by(|a, b| (a.0 * a.0 + a.1 * a.1).total_cmp(&(b.0 * b.0 + b.1 * b.1)));
    modes
}

/// The mode that rings nearest a pitch (log2 Hz).
fn plate_mode(pitch: f32) -> (f32, f32, f32) {
    thread_local!(static MODES: Vec<(f32, f32, f32)> = plate_modes());
    MODES.with(|modes| {
        let k = |m: &(f32, f32, f32)| m.0 * m.0 + m.1 * m.1;
        let want = k(&modes[0]) * 2f32.powf(pitch) / PLATE_BASE;
        // between the two signs of a mode (same frequency), alternate by octave for variety
        let sign = if (pitch.floor() as i32) % 2 == 0 { 1.0 } else { -1.0 };
        *modes.iter().filter(|m| m.2 == sign).min_by(|a, b| (k(a) - want).abs().total_cmp(&(k(b) - want).abs())).unwrap()
    })
}

fn plate_field((n, m, s): (f32, f32, f32), x: f32, y: f32) -> f32 {
    use std::f32::consts::PI;
    (n * PI * x).cos() * (m * PI * y).cos() + s * (m * PI * x).cos() * (n * PI * y).cos()
}

/// A tube's plate square: centre and half-side, px.
fn plate_square(r: &Rect) -> ([f32; 2], f32) {
    ([r[0] + r[2] * 0.5, r[1] + r[3] * 0.5], r[3] * 0.5 - MARGIN * 2.0)
}

/// A VU meter's geometry in its tube: the needle's pivot (below the tube) and scale radius.
fn vu_geometry(r: &Rect) -> (crate::trace::Pt, f32) {
    ([r[0] + r[2] * 0.5, r[1] + r[3] * 1.12], r[3] * 0.86)
}

/// Needle angle (radians from upright) for a deflection.
fn vu_angle(d: f32) -> f32 {
    (-VU_SWEEP + 2.0 * VU_SWEEP * d).to_radians()
}

/// Deflection for a VU reading.
fn vu_deflection(vu: f32) -> f32 {
    0.708 * 10f32.powf(vu / 20.0)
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
        let plate = |seed| Plate { pitch: PLATE_BASE.log2(), level: 0.0, field: vec![0.0; PLATE_GRID * PLATE_GRID], seed };
        Scopes { panels, gain, intensity, fft, window, norm, level: [floor.clone(), floor], needle: [(0.0, 0.0); 2], plates: [plate(1), plate(2)] }
    }

    pub fn set_intensity(&mut self, intensity: f32) {
        self.intensity = intensity;
    }

    /// `samples`: the latest HISTORY stereo frames; `keep`: this frame's phosphor retention.
    pub fn traces(&mut self, mode: Mode, samples: &[[f32; 2]], dt: f32, keep: f32) -> Traces {
        match mode {
            Mode::Waveform => self.waveform(samples, keep),
            Mode::Spectrum => self.spectrum(samples, dt, keep),
            Mode::Xy => self.xy(samples, keep),
            Mode::Vu => self.vu(samples, dt, keep),
            Mode::Chladni => self.chladni(samples, dt, keep),
        }
    }

    fn chladni(&mut self, samples: &[[f32; 2]], dt: f32, keep: f32) -> Traces {
        let n = samples.len();
        let bin_hz = RATE as f32 / FFT_SIZE as f32;
        let follow = |tau: f32| 1.0 - (-dt / tau).exp();
        let mut tubes: [Vec<[f32; 2]>; 2] = Default::default();
        let mut step = 0.0;
        for ch in 0..2 {
            let mut buf: Vec<Complex<f32>> = (0..FFT_SIZE)
                .map(|i| Complex::new(samples[n - FFT_SIZE + i][ch] * self.window[i], 0.0))
                .collect();
            self.fft.process(&mut buf);
            // the strongest pitch, weighted +3 dB/octave as the spectrum is
            let (lo, hi) = ((PLATE_F.0 / bin_hz) as usize, (PLATE_F.1 / bin_hz) as usize);
            let (peak, power) = (lo..hi)
                .map(|b| (b, buf[b].norm_sqr() * b as f32))
                .fold((lo, 0.0), |best, x| if x.1 > best.1 { x } else { best });
            let recent = &samples[n - 2048..];
            let rms = (recent.iter().map(|s| s[ch] * s[ch]).sum::<f32>() / recent.len() as f32).sqrt();
            let plate = &mut self.plates[ch];
            let loud = (rms * self.gain * 2.0).min(1.0);
            plate.level += (loud - plate.level) * follow(PLATE_LEVEL_TAU);
            if power > 0.0 && rms > 1e-3 {
                let pitch = (peak as f32 * bin_hz).log2();
                plate.pitch += (pitch - plate.pitch) * follow(PLATE_PITCH_TAU);
            }
            let mode = plate_mode(plate.pitch);
            let cell = |i: usize| i as f32 / (PLATE_GRID - 1) as f32;
            let flow = follow(PLATE_SAND_TAU);
            for j in 0..PLATE_GRID {
                for i in 0..PLATE_GRID {
                    let v = &mut plate.field[j * PLATE_GRID + i];
                    *v += (plate_field(mode, cell(i), cell(j)) - *v) * flow;
                }
            }
            let (c, half) = plate_square(&self.panels[ch]);
            let at = |i: f32, j: f32| -> crate::trace::Pt {
                let k = (PLATE_GRID - 1) as f32;
                [c[0] + (i / k * 2.0 - 1.0) * half, c[1] + (j / k * 2.0 - 1.0) * half]
            };
            let strokes = crate::physics::contours(&plate.field, PLATE_GRID, PLATE_GRID, 0.0, at);
            let strokes: Vec<Vec<[f32; 2]>> = crate::physics::nearest_first(strokes.into_iter().map(|s| (s, 1.0)).collect())
                .into_iter()
                .map(|(s, _)| s)
                .filter(|s| s.len() > 1)
                .collect();
            let length = |s: &[[f32; 2]]| s.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum::<f32>();
            let len: f32 = strokes.iter().map(|s| length(s)).sum();
            if len <= 0.0 {
                tubes[ch] = vec![c; PLATE_POINTS];
                continue;
            }
            // Each line resampled evenly; the beam jumps between lines in one segment, so a
            // jump's light is spread thin. Both tubes need PLATE_POINTS: the spare points go
            // back over the last line.
            let spacing = len / (PLATE_POINTS - 2 * strokes.len() - 8).max(PLATE_POINTS / 2) as f32;
            step += spacing / 2.0;
            let jitter = PLATE_JITTER * plate.level;
            let mut out: Vec<[f32; 2]> = Vec::with_capacity(PLATE_POINTS);
            for line in &strokes {
                out.push(line[0]);
                let mut carry = spacing;
                for w in line.windows(2) {
                    let d = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
                    let mut u = carry;
                    while u < d {
                        let f = u / d;
                        out.push([w[0][0] + (w[1][0] - w[0][0]) * f, w[0][1] + (w[1][1] - w[0][1]) * f]);
                        u += spacing;
                    }
                    carry = u - d;
                }
                out.push(line[line.len() - 1]);
            }
            out.truncate(PLATE_POINTS);
            let mut back = out.len();
            while out.len() < PLATE_POINTS {
                back = back.saturating_sub(1).max(1);
                out.push(out[back - 1]);
            }
            for p in &mut out {
                plate.seed = plate.seed.wrapping_mul(1664525).wrapping_add(1013904223);
                p[0] += ((plate.seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * jitter;
                plate.seed = plate.seed.wrapping_mul(1664525).wrapping_add(1013904223);
                p[1] += ((plate.seed >> 8) as f32 / (1 << 24) as f32 - 0.5) * jitter;
            }
            tubes[ch] = out;
        }
        let level = 0.25 + 0.75 * (self.plates[0].level + self.plates[1].level) * 0.5;
        Traces { tubes, energy: self.intensity * step * (1.0 - keep) * level }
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

    fn vu(&mut self, samples: &[[f32; 2]], dt: f32, keep: f32) -> Traces {
        let n = ((dt * RATE as f32) as usize).clamp(256, samples.len());
        let recent = &samples[samples.len() - n..];
        let mut tubes: [Vec<[f32; 2]>; 2] = Default::default();
        let mut len = 0.0;
        for ch in 0..2 {
            let rms = (recent.iter().map(|s| s[ch] * s[ch]).sum::<f32>() / n as f32).sqrt();
            let target = (rms / VU_REF * 0.708).min(VU_PIN * 1.5);
            let (mut d, mut v) = self.needle[ch];
            let steps = (dt / 0.002).ceil().max(1.0) as usize;
            let h = dt / steps as f32;
            for _ in 0..steps {
                v += (VU_OMEGA * VU_OMEGA * (target - d) - 2.0 * VU_DAMPING * VU_OMEGA * v) * h;
                d += v * h;
                if d > VU_PIN {
                    (d, v) = (VU_PIN, -0.3 * v.abs()); // hits the stop
                } else if d < 0.0 {
                    (d, v) = (0.0, 0.0);
                }
            }
            self.needle[ch] = (d, v);
            let (pivot, radius) = vu_geometry(&self.panels[ch]);
            let a = vu_angle(d);
            let (r0, r1) = (radius * 0.36, radius * 1.03);
            len = r1 - r0;
            tubes[ch] = (0..NEEDLE_POINTS)
                .map(|i| {
                    let r = r0 + (r1 - r0) * i as f32 / (NEEDLE_POINTS - 1) as f32;
                    [pivot[0] + r * a.sin(), pivot[1] - r * a.cos()]
                })
                .collect();
        }
        let step = len / (NEEDLE_POINTS - 1) as f32;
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
            Mode::Vu => {
                // the meter face: scale arc, red zone from 0 to +3, ticks and numbers
                let (pivot, radius) = vu_geometry(r);
                let at = |d: f32, rad: f32| {
                    let a = vu_angle(d);
                    (pivot[0] + rad * a.sin(), pivot[1] - rad * a.cos())
                };
                let arc = |c: &mut Canvas, d0: f32, d1: f32, rad: f32, v: u8| {
                    let n = 120;
                    for i in 0..n {
                        let (t0, t1) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
                        c.line(at(d0 + (d1 - d0) * t0, rad), at(d0 + (d1 - d0) * t1, rad), v);
                    }
                };
                arc(&mut c, 0.0, 1.0, radius, 170);
                let zero = vu_deflection(0.0);
                for k in 1..=4 {
                    arc(&mut c, zero, 1.0, radius + k as f32 * 2.5, 255); // the "red" zone, as a heavy band
                }
                let marks: [(f32, &str); 11] = [(-20.0, "20"), (-10.0, "10"), (-7.0, "7"), (-5.0, "5"), (-3.0, "3"), (-2.0, "2"),
                                                (-1.0, "1"), (0.0, "0"), (1.0, "1"), (2.0, "2"), (3.0, "3")];
                for (vu, text) in marks {
                    let d = vu_deflection(vu);
                    c.line(at(d, radius), at(d, radius + 16.0), 255);
                    let (lx, ly) = at(d, radius + 34.0);
                    c.label(text, small, lx.round() as i64, ly.round() as i64 - 9, true);
                }
                for i in 0..=10 {
                    // percent ticks inside the arc
                    let d = i as f32 / 10.0;
                    c.line(at(d, radius - 8.0), at(d, radius), 150);
                }
                let (lx, ly) = at(0.04, radius + 34.0);
                c.label("-", small, lx.round() as i64 - 18, ly.round() as i64 - 9, true);
                let (rx, ry) = at(1.0, radius + 34.0);
                c.label("+", small, rx.round() as i64 + 16, ry.round() as i64 - 9, true);
                c.label("VU", font, (r[0] + r[2] * 0.5) as i64, (r[1] + r[3] * 0.62) as i64, true);
                c.label(["L", "R"][k], font, x0 + 24, y0 + 18, false);
            }
            Mode::Chladni => {
                // the plate's edge
                let (mid, half) = plate_square(r);
                let e = half + 6.0;
                let (sx0, sx1, sy0, sy1) = (mid[0] - e, mid[0] + e, mid[1] - e, mid[1] + e);
                c.line((sx0, sy0), (sx1, sy0), 150);
                c.line((sx1, sy0), (sx1, sy1), 150);
                c.line((sx1, sy1), (sx0, sy1), 150);
                c.line((sx0, sy1), (sx0, sy0), 150);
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
