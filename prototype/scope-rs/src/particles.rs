//! Particle-detector screen saver: a bubble chamber.


use crate::physics::{circle, lit_path, smooth, Lit, Rng, Sim};
use crate::trace::{Path, Pt, Stroke};

const CHAMBER: f32 = 0.95;
const FIELD: f32 = 1.2; // magnetic field: a track of momentum p curls with radius p / FIELD

fn inside(p: Pt) -> bool {
    p[0] * p[0] + p[1] * p[1] < CHAMBER * CHAMBER
}

/// A charged particle's track through the chamber's magnetic field from `p`, heading at
/// `angle`, with momentum `mom` and charge `q`, losing momentum to the liquid as it goes
/// (faster the slower it is), so slow particles spiral in.
fn track(mut p: Pt, mut angle: f32, mut mom: f32, q: f32, loss: f32) -> Stroke {
    const DS: f32 = 0.006;
    let mut s = vec![p];
    for _ in 0..4000 {
        angle += q * FIELD / mom * DS;
        p = [p[0] + angle.cos() * DS, p[1] + angle.sin() * DS];
        if !inside(p) {
            break;
        }
        s.push(p);
        mom -= loss * DS / mom.max(0.05);
        if mom < 0.02 {
            break;
        }
    }
    s
}

/// The first `f` (0-1) of a stroke, by points.
fn part(s: &Stroke, f: f32) -> Stroke {
    s[..((s.len() as f32 * f).ceil() as usize).clamp(1, s.len())].to_vec()
}

// --------------------------------------------------------------------------- bubble chamber

const PICTURE: f32 = 6.0; // seconds per photograph
const GROW: f32 = 0.6;
const FADE: f32 = 1.2;

/// A liquid-hydrogen bubble chamber, one photograph after another: a beam crosses the
/// chamber, one beam particle hits a proton and sprays secondaries that curl in the
/// magnetic field (positive one way, negative the other), a neutral particle decays in
/// flight into a V, a photon converts to an electron-positron pair that spirals apart, and
/// knocked-on electrons (delta rays) curl off the beam tracks. Fiducial crosses mark the
/// glass, as in the photographs.
pub struct Bubble {
    rng: Rng,
    shown: Option<usize>,
    tracks: Vec<Lit>,
}

impl Bubble {
    pub fn new(seed: u64) -> Bubble {
        Bubble { rng: Rng::new(seed), shown: None, tracks: Vec::new() }
    }

    fn photograph(&mut self) {
        let rng = &mut self.rng;
        let mut tracks: Vec<Lit> = Vec::new();
        let beams = 4 + (rng.next() * 3.0) as usize;
        let hit = (rng.next() * beams as f32) as usize;
        for b in 0..beams {
            let y = -0.55 + 1.1 * (b as f32 + rng.range(0.2, 0.8)) / beams as f32;
            let start = [-(CHAMBER * CHAMBER - y * y).sqrt() + 0.01, y];
            let mut beam = track(start, rng.range(-0.04, 0.04), 7.0, 1.0, 0.001);
            if b == hit {
                // the interaction
                let at = (beam.len() as f32 * rng.range(0.3, 0.55)) as usize;
                beam.truncate(at.max(2));
                let vertex = beam[beam.len() - 1];
                let n = 2 + (rng.next() * 5.0) as usize;
                for i in 0..n {
                    let q = if i % 2 == 0 { 1.0 } else { -1.0 };
                    let mom = 0.25 + 2.5 * rng.next().powi(2);
                    tracks.push((track(vertex, rng.normal() * 0.55, mom, q, 0.015), 1.0));
                }
                if rng.chance(0.75) {
                    // a neutral (Λ or K⁰) flies unseen, then decays: a V
                    let a = rng.normal() * 0.35;
                    let d = rng.range(0.12, 0.3);
                    let at = [vertex[0] + d * a.cos(), vertex[1] + d * a.sin()];
                    if inside(at) {
                        let open = rng.range(0.15, 0.4);
                        tracks.push((track(at, a + open, rng.range(0.3, 1.0), 1.0, 0.015), 1.0));
                        tracks.push((track(at, a - open, rng.range(0.25, 0.7), -1.0, 0.015), 1.0));
                    }
                }
            }
            // delta rays: low-energy electrons knocked out of the liquid, curling off
            for _ in 0..(rng.next() * 3.0) as usize {
                let p = beam[(rng.next() * (beam.len() - 1) as f32) as usize];
                tracks.push((track(p, rng.range(0.6, 2.4), rng.range(0.03, 0.09), -1.0, 0.004), 0.8));
            }
            tracks.push((beam, 1.0));
        }
        if rng.chance(0.65) {
            // a photon converts: an electron and a positron spiralling apart
            let at = [rng.range(-0.2, 0.6), rng.range(-0.5, 0.5)];
            let a = rng.range(-0.4, 0.4);
            for q in [1.0, -1.0] {
                tracks.push((track(at, a, rng.range(0.15, 0.45), q, 0.02), 0.9));
            }
        }
        self.tracks = tracks;
    }
}

impl Sim for Bubble {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let k = (t / PICTURE) as usize;
        if self.shown != Some(k) {
            self.shown = Some(k);
            self.photograph();
        }
        let tau = t - k as f32 * PICTURE;
        let (grow, fade) = (smooth(tau / GROW), 1.0 - smooth((tau - (PICTURE - FADE)) / FADE));
        let mut out: Vec<Lit> = vec![(circle([0.0, 0.0], CHAMBER, 120), 0.35)];
        for (x, y) in [(-0.5, 0.5), (0.0, 0.62), (0.5, 0.5), (-0.62, 0.0), (0.62, 0.0), (-0.5, -0.5), (0.0, -0.62), (0.5, -0.5)] {
            out.push((vec![[x - 0.03, y], [x + 0.03, y]], 0.7));
            out.push((vec![[x, y - 0.03], [x, y + 0.03]], 0.7));
        }
        for (s, b) in &self.tracks {
            out.push((part(s, grow), b * fade.max(0.02)));
        }
        lit_path(&out, size)
    }
}
