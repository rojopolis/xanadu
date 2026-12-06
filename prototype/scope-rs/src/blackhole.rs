//! Screen saver: a black hole's accretion disc, seen almost edge-on, as in Interstellar's
//! Gargantua or Jean-Pierre Luminet's 1979 simulation.
//!
//! The disc is clumps of gas on circular orbits, each turning at its Keplerian rate
//! (ω ∝ r^-1.5), so the inner disc races round and the clumps shear into streaks. The near
//! half of the disc crosses in front of the shadow. Light from the far half bends round
//! the hole: it's drawn through a point-mass lens (an image at b' = (b + √(b² + 4θ²)) / 2
//! along the same direction, θ growing with the gas's depth behind the hole), which lifts
//! it into the arch over the top of the shadow; a thinner image of the disc's underside
//! hugs the shadow below. The photon ring rims the shadow. The approaching side is drawn
//! twice (Doppler beaming makes it brighter), and the view slowly rocks in inclination.

use std::f32::consts::{PI, TAU};

use crate::physics::{Rng, Sim};
use crate::trace::{ordered_path, Path, Pt, Stroke};

// In units of the shadow's radius.
const R_IN: f32 = 1.1; // innermost stable orbit: close in, as round a fast-spinning hole
const R_OUT: f32 = 3.9;
const EXTENT: f32 = 3.7; // drawn to fit the tube's picture box
const LENS2: f32 = 0.9; // squared Einstein radius for gas 1 unit behind the hole
const PHOTON_RING: f32 = 1.0;
const UNDERSIDE: f32 = 0.2; // the lower image's width relative to the upper one's
const SPIN: f32 = 0.95; // rad/s at r = 1 (ω = SPIN r^-1.5)
const CLUMPS: usize = 260;
const STEP: f32 = 0.02; // rad between points along a clump's orbit

struct Clump {
    r: f32,
    phase: f32, // orbital angle at t = 0
    len: f32,   // rad of orbit it spans
}

pub struct BlackHole {
    clumps: Vec<Clump>,
    spin: f32,   // +1 or -1: which way the disc turns
    rock: f32,   // phase of the slow change in inclination
}

/// Where a point of the disc appears, as seen from inclination `inc` (0 face-on, π/2
/// edge-on): its unlensed position (x right, y up) and how far behind the hole it is.
fn project(r: f32, a: f32, inc: f32) -> (Pt, f32) {
    let depth = r * a.sin();
    ([r * a.cos(), depth * inc.cos()], depth)
}

/// The images of a disc point that are drawn: (upper, lower) — the gas itself (lensed if
/// it's behind the hole) and, for the far half, the thin image of its underside.
fn images(r: f32, a: f32, inc: f32) -> (Option<Pt>, Option<Pt>) {
    let (p, depth) = project(r, a, inc);
    if depth <= 0.0 {
        return (Some(p), None); // in front of the hole: seen directly
    }
    let b = (p[0] * p[0] + p[1] * p[1]).sqrt().max(1e-4);
    let theta2 = LENS2 * depth.powf(0.72); // no bending at the sides, more the further behind
    let b1 = (b + (b * b + 4.0 * theta2).sqrt()) / 2.0;
    let (ux, uy) = (p[0] / b, p[1] / b);
    let upper = (b1 > PHOTON_RING).then_some([ux * b1, uy * b1]);
    // The underside's image: opposite the hole, squeezed against the photon ring.
    let b2 = PHOTON_RING * 1.03 + (b1 - PHOTON_RING) * UNDERSIDE * (depth / r).sqrt();
    let lower = (uy > 0.15 && r < 2.8).then_some([-ux * b2, -uy * b2]);
    (upper, lower)
}

impl BlackHole {
    pub fn new(seed: u64) -> BlackHole {
        let mut rng = Rng::new(seed);
        let clumps = (0..CLUMPS)
            .map(|_| {
                let u = rng.next();
                let r = R_IN + (R_OUT - R_IN) * u.powf(1.7); // denser towards the middle
                Clump { r, phase: rng.range(0.0, TAU), len: rng.range(0.25, 1.6) * (0.6 + 0.4 * r / R_OUT) }
            })
            .collect();
        BlackHole { clumps, spin: if rng.next() < 0.5 { 1.0 } else { -1.0 }, rock: rng.range(0.0, TAU) }
    }

    /// The strokes at time `t` (s) in a box of `size` px.
    pub fn strokes(&self, t: f32, size: f32) -> Vec<Stroke> {
        let inc = (83.0 + 4.0 * (t * TAU / 70.0 + self.rock).sin()) * PI / 180.0;
        let roll = 2.5f32.to_radians() * (t * TAU / 97.0 + self.rock * 1.7).sin();
        let scale = size * 0.5 / EXTENT;
        let (cr, sr) = (roll.cos(), roll.sin());
        let screen = |p: Pt| -> Pt {
            let (x, y) = (p[0] * cr - p[1] * sr, p[0] * sr + p[1] * cr);
            [size / 2.0 + x * scale, size / 2.0 - y * scale]
        };

        let mut pieces: Vec<(f32, Stroke)> = Vec::new(); // (angle round the hole, stroke)
        let mut push = |s: &mut Stroke, twice: bool| {
            if s.len() > 1 {
                let mut s = std::mem::take(s);
                if twice {
                    let back: Vec<Pt> = s.iter().rev().skip(1).copied().collect();
                    s.extend(back);
                }
                let m = s[s.len() / 2];
                pieces.push(((m[1] - size / 2.0).atan2(m[0] - size / 2.0), s));
            }
            s.clear();
        };

        for c in &self.clumps {
            let a0 = c.phase + self.spin * SPIN * c.r.powf(-1.5) * t;
            let n = (c.len / STEP).ceil() as usize;
            let (mut up, mut low): (Stroke, Stroke) = (Vec::new(), Vec::new());
            let mut was_bright = false;
            for i in 0..=n {
                let a = a0 + c.len * i as f32 / n as f32;
                let (u, l) = images(c.r, a, inc);
                // Gas coming towards us (its depth shrinking) is beamed brighter.
                let bright = self.spin * a.cos() < 0.0 && c.r < 2.6;
                if i > 0 && bright != was_bright {
                    // a piece is all bright or all not: start a new one, joined to this
                    let joint = up.last().copied();
                    push(&mut up, was_bright);
                    up.extend(joint);
                }
                was_bright = bright;
                match u {
                    Some(p) => up.push(screen(p)),
                    None => push(&mut up, bright),
                }
                match l {
                    Some(p) => low.push(screen(p)),
                    None => push(&mut low, false),
                }
            }
            push(&mut up, was_bright);
            push(&mut low, false);
        }
        // Round the hole in order, so the beam's moves between clumps skirt the shadow
        // rather than cutting across it.
        pieces.sort_by(|a, b| a.0.total_cmp(&b.0));

        let ring: Stroke = (0..=240)
            .map(|i| {
                let a = TAU * i as f32 / 240.0;
                screen([PHOTON_RING * a.cos(), PHOTON_RING * a.sin()])
            })
            .collect();
        let mut strokes = vec![ring.clone(), ring];
        strokes.extend(pieces.into_iter().map(|p| p.1));
        strokes
    }

}

impl Sim for BlackHole {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        ordered_path(&self.strokes(t, size))
    }
}
