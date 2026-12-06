//! Wave and field screen savers: Chladni figures, magnetic field lines, and ripples.

use std::f32::consts::PI;

use crate::physics::{circle, clipped_circle, contours, lit_path, smooth, Lit, Rng, Sim};
use crate::trace::{Path, Pt, Stroke};

// ------------------------------------------------------------------------------ Chladni

const PLATE: f32 = 0.8; // half-width of the plate, unit coordinates
const GRID: usize = 90;
const HOLD: f32 = 7.0;
const MORPH: f32 = 3.0;

/// Chladni figures: the lines where sand collects on a vibrating square plate, the nodes
/// of its standing wave cos(nπx)cos(mπy) ± cos(mπx)cos(nπy). Every ten seconds the plate
/// is driven at another mode and the sand flows into the new pattern.
pub struct Chladni {
    modes: Vec<(f32, f32, f32)>, // n, m, ±
}

impl Chladni {
    pub fn new(seed: u64) -> Chladni {
        let mut rng = Rng::new(seed);
        let mut modes: Vec<(f32, f32, f32)> = Vec::new();
        while modes.len() < 64 {
            let n = (rng.range(1.0, 6.0)) as i32;
            let m = (rng.range(n as f32 + 1.0, 9.0)) as i32;
            let mode = (n as f32, m as f32, rng.sign());
            if modes.last() != Some(&mode) {
                modes.push(mode);
            }
        }
        Chladni { modes }
    }
}

fn plate(mode: (f32, f32, f32), x: f32, y: f32) -> f32 {
    let (n, m, s) = mode;
    (n * PI * x).cos() * (m * PI * y).cos() + s * (m * PI * x).cos() * (n * PI * y).cos()
}

impl Sim for Chladni {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let k = (t / (HOLD + MORPH)) as usize;
        let s = smooth((t - k as f32 * (HOLD + MORPH) - HOLD) / MORPH);
        let (a, b) = (self.modes[k % self.modes.len()], self.modes[(k + 1) % self.modes.len()]);
        let cell = |i: f32| i / (GRID - 1) as f32;
        let mut v = vec![0f32; GRID * GRID];
        for j in 0..GRID {
            for i in 0..GRID {
                let (x, y) = (cell(i as f32), cell(j as f32));
                v[j * GRID + i] = (1.0 - s) * plate(a, x, y) + s * plate(b, x, y);
            }
        }
        let at = |i: f32, j: f32| [(cell(i) * 2.0 - 1.0) * PLATE, (1.0 - cell(j) * 2.0) * PLATE];
        let mut out: Vec<Lit> = contours(&v, GRID, GRID, 0.0, at).into_iter().map(|c| (c, 1.1)).collect();
        let e = PLATE * 1.02;
        out.push((vec![[-e, -e], [e, -e], [e, e], [-e, e], [-e, -e]], 0.5));
        lit_path(&out, size)
    }
}

// ------------------------------------------------------------------------- field lines

struct Dipole {
    amp: Pt,
    freq: Pt,
    phase: Pt,
    turn: f32, // rad/s
    angle: f32,
}

impl Dipole {
    fn at(&self, t: f32) -> (Pt, Pt) {
        let c = [self.amp[0] * (self.freq[0] * t + self.phase[0]).sin(), self.amp[1] * (self.freq[1] * t + self.phase[1]).sin()];
        let a = self.angle + self.turn * t;
        (c, [a.cos(), a.sin()])
    }
}

const NEAR: f32 = 0.06; // field lines start and end this far from a magnet's centre
const STEP: f32 = 0.012;

/// Bar magnets drifting and turning, with their field lines: lines from each north pole
/// run to a south pole (often another magnet's) or out of the picture, and break and
/// reconnect as the magnets move, like loops on the Sun.
pub struct Fields {
    magnets: Vec<Dipole>,
}

impl Fields {
    pub fn new(seed: u64) -> Fields {
        let mut rng = Rng::new(seed);
        let n = if rng.chance(0.5) { 2 } else { 3 };
        let magnets = (0..n)
            .map(|_| Dipole {
                amp: [rng.range(0.25, 0.55), rng.range(0.25, 0.55)],
                freq: [rng.range(0.05, 0.13), rng.range(0.05, 0.13)],
                phase: [rng.range(0.0, 2.0 * PI), rng.range(0.0, 2.0 * PI)],
                turn: rng.range(0.05, 0.2) * rng.sign(),
                angle: rng.range(0.0, 2.0 * PI),
            })
            .collect();
        Fields { magnets }
    }
}

fn field(p: Pt, mags: &[(Pt, Pt)]) -> Pt {
    let mut b = [0.0, 0.0];
    for (c, m) in mags {
        let r = [p[0] - c[0], p[1] - c[1]];
        let d2 = r[0] * r[0] + r[1] * r[1] + 1e-5;
        let d = d2.sqrt();
        let u = [r[0] / d, r[1] / d];
        let mu = m[0] * u[0] + m[1] * u[1];
        let k = 1.0 / (d2 * d);
        b[0] += (3.0 * mu * u[0] - m[0]) * k;
        b[1] += (3.0 * mu * u[1] - m[1]) * k;
    }
    b
}

/// A field line from `p`, along the field (`dir` 1) or against it (-1). Returns the line
/// and whether it ended at a magnet (rather than leaving the picture).
fn trace(mut p: Pt, dir: f32, mags: &[(Pt, Pt)]) -> (Stroke, bool) {
    let unit = |b: Pt| {
        let l = (b[0] * b[0] + b[1] * b[1]).sqrt().max(1e-9);
        [b[0] / l * dir, b[1] / l * dir]
    };
    let mut line = vec![p];
    for i in 0..300 {
        let k1 = unit(field(p, mags));
        let mid = [p[0] + k1[0] * STEP / 2.0, p[1] + k1[1] * STEP / 2.0];
        let k2 = unit(field(mid, mags));
        p = [p[0] + k2[0] * STEP, p[1] + k2[1] * STEP];
        line.push(p);
        if p[0].hypot(p[1]) > 1.15 {
            return (line, false);
        }
        if i > 4 && mags.iter().any(|(c, _)| (p[0] - c[0]).hypot(p[1] - c[1]) < NEAR) {
            return (line, true);
        }
    }
    (line, true)
}

impl Sim for Fields {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let mags: Vec<(Pt, Pt)> = self.magnets.iter().map(|d| d.at(t)).collect();
        let mut out: Vec<Lit> = Vec::new();
        for (c, m) in &mags {
            let a = m[1].atan2(m[0]);
            for k in -3..=3 {
                let off = k as f32 * 0.3;
                let north = [c[0] + NEAR * (a + off).cos(), c[1] + NEAR * (a + off).sin()];
                out.push((trace(north, 1.0, &mags).0, 0.8));
                // lines into the south pole from outside (the closed ones are drawn already)
                let south = [c[0] - NEAR * (a + off).cos(), c[1] - NEAR * (a + off).sin()];
                if let (line, false) = trace(south, -1.0, &mags) {
                    out.push((line, 0.8));
                }
            }
            // the magnet: a bar, its north half marked
            let (u, v) = ([m[0] * 0.05, m[1] * 0.05], [-m[1] * 0.018, m[0] * 0.018]);
            let corner = |a: f32, b: f32| [c[0] + u[0] * a + v[0] * b, c[1] + u[1] * a + v[1] * b];
            out.push((vec![corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0), corner(-1.0, -1.0)], 1.6));
            out.push((vec![corner(0.0, -1.0), corner(0.0, 1.0)], 1.6));
            out.push((vec![corner(0.5, -1.0), corner(1.0, 0.0), corner(0.5, 1.0)], 1.6));
        }
        lit_path(&out, size)
    }
}

// ------------------------------------------------------------------------------ ripples

const C: f32 = 0.3; // wave speed, unit coordinates per second
const EMIT: f32 = 0.45; // seconds between wavefronts

#[derive(Clone, Copy, PartialEq)]
enum Scene {
    Pair,     // two sources in phase: the fronts' crossings trace the interference pattern
    Sonic,    // a source speeding up through the speed of sound: Doppler, then a Mach cone
    Circling, // a source on a circle: the fronts bunch up ahead of it, a spiral
}

/// Circular wavefronts spreading from moving sources: an interfering pair, a source
/// accelerating through the sound barrier into a Mach cone, and one going round in a
/// circle. The fronts fade as they spread.
pub struct Ripples {
    scene: Scene,
    began: f32,
    next: f32,
    fronts: Vec<(f32, Pt)>, // when and where each was emitted
}

impl Ripples {
    pub fn new(seed: u64) -> Ripples {
        let scene = [Scene::Pair, Scene::Sonic, Scene::Circling][(seed % 3) as usize];
        Ripples { scene, began: 0.0, next: 0.0, fronts: Vec::new() }
    }

    fn length(&self) -> f32 {
        match self.scene {
            Scene::Sonic => 13.0,
            _ => 24.0,
        }
    }

    /// The sources' positions `tau` s into the scene.
    fn sources(&self, tau: f32) -> Vec<Pt> {
        match self.scene {
            Scene::Pair => vec![[-0.22, 0.0], [0.22, 0.0]],
            Scene::Sonic if tau < 9.3 => vec![[-1.3 + C * (0.5 * tau + 0.05 * tau * tau), 0.0]],
            Scene::Sonic => vec![],
            Scene::Circling => {
                let a = tau * 0.85 * C / 0.35;
                vec![[0.35 * a.cos(), 0.35 * a.sin()]]
            }
        }
    }
}

impl Sim for Ripples {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        if t - self.began > self.length() {
            self.scene = match self.scene {
                Scene::Pair => Scene::Sonic,
                Scene::Sonic => Scene::Circling,
                Scene::Circling => Scene::Pair,
            };
            self.began = t;
            self.next = t;
        }
        while self.next <= t {
            for p in self.sources(self.next - self.began) {
                self.fronts.push((self.next, p));
            }
            self.next += EMIT;
        }
        self.fronts.retain(|(born, _)| (t - born) * C < 2.2);
        let mut out: Vec<Lit> = Vec::new();
        for (born, p) in &self.fronts {
            let age = t - born;
            let b = 1.1 * (-age / 5.0).exp();
            out.extend(clipped_circle(*p, (age * C).max(0.003), 1.0).into_iter().map(|s| (s, b)));
        }
        for p in self.sources(t - self.began) {
            out.push((circle(p, 0.02, 12), 2.2));
        }
        lit_path(&out, size)
    }
}
