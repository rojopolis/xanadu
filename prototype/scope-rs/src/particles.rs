//! Particle-detector screen savers: a bubble chamber and a cloud chamber.

use std::f32::consts::{PI, TAU};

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

// ---------------------------------------------------------------------------- cloud chamber

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Alpha, // short, thick, straight, all the same length (one isotope, one energy)
    Beta,  // thin and wandering, knocked about by the gas
    Muon,  // a cosmic-ray muon: thin, straight, right across
}

struct Wisp {
    born: f32,
    kind: Kind,
    line: Stroke,
}

const SOURCE: Pt = [-0.88, -0.25];

/// A diffusion cloud chamber with a radioactive source at one side: alpha particles burst
/// out of it as short, thick, equal-length tracks, beta particles leave thin wandering
/// trails anywhere, and now and then a cosmic-ray muon streaks straight across. Each
/// trail of droplets spreads, drifts down and evaporates within a couple of seconds.
pub struct Cloud {
    rng: Rng,
    wisps: Vec<Wisp>,
    last: f32,
}

impl Cloud {
    pub fn new(seed: u64) -> Cloud {
        Cloud { rng: Rng::new(seed), wisps: Vec::new(), last: 0.0 }
    }

    fn spawn(&mut self, t: f32, kind: Kind) {
        let rng = &mut self.rng;
        let line = match kind {
            Kind::Alpha => {
                let a = rng.range(-0.75, 0.75);
                let l = 0.48 * (1.0 + 0.04 * rng.normal());
                let s = 0.05;
                vec![[SOURCE[0] + s * a.cos(), SOURCE[1] + s * a.sin()], [SOURCE[0] + l * a.cos(), SOURCE[1] + l * a.sin()]]
            }
            Kind::Beta => {
                let mut p = [rng.range(-0.7, 0.7), rng.range(-0.7, 0.7)];
                let mut a = rng.range(0.0, TAU);
                let mut line = vec![p];
                for _ in 0..(rng.range(15.0, 45.0) as usize) {
                    a += rng.normal() * 0.3;
                    p = [p[0] + 0.022 * a.cos(), p[1] + 0.022 * a.sin()];
                    if !inside(p) {
                        break;
                    }
                    line.push(p);
                }
                line
            }
            Kind::Muon => {
                let (a, off) = (rng.range(-PI / 2.0 - 0.6, -PI / 2.0 + 0.6), rng.range(-0.6, 0.6));
                let (d, n) = ([a.cos(), a.sin()], [-a.sin(), a.cos()]);
                let c = [n[0] * off, n[1] * off];
                let half = (CHAMBER * CHAMBER - off * off).max(0.0).sqrt();
                vec![[c[0] - d[0] * half, c[1] - d[1] * half], [c[0] + d[0] * half, c[1] + d[1] * half]]
            }
        };
        self.wisps.push(Wisp { born: t, kind, line });
    }
}

fn life(kind: Kind) -> f32 {
    match kind {
        Kind::Alpha => 2.2,
        Kind::Beta => 2.6,
        Kind::Muon => 2.0,
    }
}

impl Sim for Cloud {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let dt = (t - self.last).clamp(0.0, 0.1);
        self.last = t;
        for (kind, rate) in [(Kind::Alpha, 2.5), (Kind::Beta, 1.3), (Kind::Muon, 0.15)] {
            if self.rng.chance(rate * dt) {
                self.spawn(t, kind);
            }
        }
        self.wisps.retain(|w| t - w.born < life(w.kind));
        let mut out: Vec<Lit> = vec![(circle([0.0, 0.0], CHAMBER, 120), 0.3)];
        let s = SOURCE;
        out.push((vec![[s[0] - 0.03, s[1] - 0.025], [s[0] + 0.02, s[1] - 0.025], [s[0] + 0.02, s[1] + 0.025], [s[0] - 0.03, s[1] + 0.025], [s[0] - 0.03, s[1] - 0.025]], 1.2));
        for w in &self.wisps {
            let age = t - w.born;
            let f = (1.0 - age / life(w.kind)).max(0.0).powf(1.5) * smooth(age / 0.06);
            let drop = 0.03 * age * age;
            // the droplets spread as the trail ages: parallel copies drifting apart
            let (copies, width, b) = match w.kind {
                Kind::Alpha => (3, 0.004 + 0.012 * age, 1.5),
                Kind::Beta => (2, 0.002 + 0.008 * age, 0.8),
                Kind::Muon => (1, 0.0, 0.9),
            };
            for c in 0..copies {
                let off = if copies == 1 { 0.0 } else { (c as f32 / (copies - 1) as f32 - 0.5) * width };
                let line: Stroke = w.line.iter().map(|p| [p[0], p[1] + off - drop]).collect();
                out.push((line, b * f));
            }
        }
        lit_path(&out, size)
    }
}
