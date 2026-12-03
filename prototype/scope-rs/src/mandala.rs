//! Screen saver for the vector tube while the burn-in saver keeps it dark: mandalas built
//! on the constructions of sacred geometry, composed as mandalas and yantras are: a bindu
//! (centre point), concentric layers outward, often closed by a square enclosure with
//! four gates (the Sri Yantra's bhupura). Ring radii step by the golden ratio φ.
//!
//! Motifs: the seven overlapping circles ("Seed of Life") and the 19-circle hexagonal
//! "Flower of Life" bounded at 3r; vesica piscis (two circles of radius r, centres r
//! apart), used for lotus petals; the Sri Yantra's nine interlocking triangles (four up,
//! five down) inside 8- and 16-petal lotus rings; Metatron's Cube (13 circles, every
//! centre joined); golden-angle phyllotaxis (137.5°); Islamic star rosettes (an
//! octagram of two squares, {n/k} stars drawn as double strapwork); and pentagrams
//! nested by φ² (self-similar, as Vastu's parts-replicate-the-whole). The beam sketches
//! each from the bindu outward; layers turn slowly, alternately in opposite directions.

use std::f32::consts::{PI, TAU};

use crate::trace::{ordered_path, Path, Pt, Stroke};

pub const SKETCH: f32 = 6.0; // seconds for the beam to sketch a new mandala in
pub const FADE: f64 = 2.5; // seconds to dissolve one at the end of its turn

const PHI: f32 = 1.618_034;
const GOLDEN_ANGLE: f32 = PI * (3.0 - 2.236_068); // 137.5077...° = 360°/φ²

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        let mut r = Rng(seed.wrapping_mul(0x9e3779b97f4a7c15) | 1);
        for _ in 0..4 {
            r.next();
        }
        r
    }
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[(self.next() * xs.len() as f32) as usize % xs.len()]
    }
    fn chance(&mut self, p: f32) -> bool {
        self.next() < p
    }
}

// ---------------------------------------------------------------------------- constructions
// All in unit coordinates centred on the origin.

fn polar(a: f32, r: f32) -> Pt {
    [r * a.cos(), r * a.sin()]
}

fn circle(c: Pt, r: f32) -> Stroke {
    let n = ((r * 160.0) as usize).clamp(24, 400);
    (0..=n).map(|i| {
        let a = TAU * i as f32 / n as f32;
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    }).collect()
}

fn arc(c: Pt, r: f32, a0: f32, a1: f32) -> Stroke {
    let n = (((a1 - a0).abs() * r * 80.0) as usize).clamp(8, 200);
    (0..=n).map(|i| {
        let a = a0 + (a1 - a0) * i as f32 / n as f32;
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    }).collect()
}

/// Star polygon {n/k} of circumradius r; a compound of rotated copies when k divides n
/// (so {8/2} is the octagram of two squares, {6/2} the hexagram).
fn star(n: u32, k: u32, r: f32, rot: f32) -> Vec<Stroke> {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(n, k);
    (0..g)
        .map(|copy| (0..=n / g).map(|j| polar(rot + TAU * ((j * k + copy) % n) as f32 / n as f32, r)).collect())
        .collect()
}

fn polygon(n: u32, r: f32, rot: f32) -> Stroke {
    (0..=n).map(|j| polar(rot + TAU * j as f32 / n as f32, r)).collect()
}

/// A vesica piscis petal between radii r0 and r1 at angle a: the lens two circles of
/// radius L/√3 make when their centres are L/√3 apart (L, the lens's length, = r1 - r0).
fn vesica(a: f32, r0: f32, r1: f32) -> Stroke {
    let (p, q) = (polar(a, r0), polar(a, r1));
    let len = r1 - r0;
    let rho = len / 3f32.sqrt();
    let mid = [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
    let nrm = [-a.sin(), a.cos()];
    let mut out = Vec::new();
    for side in [1.0f32, -1.0] {
        // the arc on this side is centred on the other side of the chord
        let c = [mid[0] - side * nrm[0] * rho / 2.0, mid[1] - side * nrm[1] * rho / 2.0];
        let (ap, aq) = ((p[1] - c[1]).atan2(p[0] - c[0]), (q[1] - c[1]).atan2(q[0] - c[0]));
        let mut d = aq - ap;
        while d > PI {
            d -= TAU;
        }
        while d < -PI {
            d += TAU;
        }
        // out along one side, p -> q, and back along the other, q -> p
        out.extend(if side > 0.0 { arc(c, rho, ap, ap + d) } else { arc(c, rho, aq, aq - d) });
    }
    out
}

/// A lotus ring: n vesica petals from r0 to r1, optionally a second ring offset half a petal.
fn lotus(n: u32, r0: f32, r1: f32, rot: f32) -> Vec<Stroke> {
    (0..n).map(|i| vesica(rot + TAU * i as f32 / n as f32, r0, r1)).collect()
}

/// A yantra's lotus ring: n broad petals standing on the circle r0, each touching its
/// neighbours at the base, swelling, and drawn to a point at r1.
fn lotus_petals(n: u32, r0: f32, r1: f32, rot: f32) -> Vec<Stroke> {
    let half = PI / n as f32;
    (0..n)
        .map(|i| {
            let a = rot + TAU * i as f32 / n as f32;
            (0..=64)
                .map(|s| {
                    // up the left edge to the tip, down the right
                    let u = s as f32 / 32.0;
                    let (side, v) = if u <= 1.0 { (-1.0, u) } else { (1.0, 2.0 - u) };
                    let w = half * (1.0 - v).powf(0.75) * (1.0 + 0.5 * (PI * v).sin());
                    polar(a + side * w, r0 + (r1 - r0) * v)
                })
                .collect()
        })
        .collect()
}

/// Seven overlapping circles: one at the centre, six on it at 60° (the "Seed of Life").
fn seed_of_life(r: f32) -> Vec<Stroke> {
    let mut v = vec![circle([0.0, 0.0], r)];
    v.extend((0..6).map(|i| circle(polar(TAU * i as f32 / 6.0, r), r)));
    v
}

/// The 19 circles of the hexagonal overlapping-circles grid within 2r of the centre
/// (the "Flower of Life"), bounded by a circle of 3r. `outer_only` leaves out the seven
/// inner circles (drawn as their own layer).
fn flower_of_life(r: f32, outer_only: bool) -> Vec<Stroke> {
    let mut v = Vec::new();
    let s3 = 3f32.sqrt();
    for i in -2i32..=2 {
        for j in -2i32..=2 {
            let c = [r * (i as f32 + j as f32 * 0.5), r * j as f32 * s3 / 2.0];
            let d = (c[0] * c[0] + c[1] * c[1]).sqrt();
            if d <= 2.0 * r + 1e-3 && !(outer_only && d <= r + 1e-3) {
                v.push(circle(c, r));
            }
        }
    }
    v.push(circle([0.0, 0.0], 3.0 * r));
    v
}

/// Metatron's Cube: 13 circles (centre, and six each at 2r and 4r) with every pair of
/// centres joined: the 2D shadows of the Platonic solids.
fn metatrons_cube(r: f32) -> Vec<Stroke> {
    let mut centres = vec![[0.0, 0.0]];
    for k in [2.0, 4.0] {
        centres.extend((0..6).map(|i| polar(TAU * i as f32 / 6.0 + PI / 6.0, k * r)));
    }
    let mut v: Vec<Stroke> = centres.iter().map(|&c| circle(c, r)).collect();
    for i in 0..centres.len() {
        for j in i + 1..centres.len() {
            v.push(vec![centres[i], centres[j]]);
        }
    }
    v
}

/// The Sri Yantra's nine interlocking triangles, four pointing up and five down, in a
/// circle of radius r (proportions after the traditional drawings).
fn sri_yantra(r: f32) -> Vec<Stroke> {
    // (apex y, base y, base half-width), y downward = +; up triangles have apex above.
    let up = [(-1.0, 0.62, 0.79), (-0.70, 0.45, 0.64), (-0.47, 0.30, 0.50), (-0.18, 0.12, 0.30)];
    let down = [(1.0, -0.66, 0.75), (0.80, -0.50, 0.70), (0.60, -0.36, 0.55), (0.42, -0.22, 0.40), (0.24, -0.06, 0.24)];
    let tri = |(apex, base, hw): (f32, f32, f32)| -> Stroke {
        vec![[0.0, apex * r], [hw * r, base * r], [-hw * r, base * r], [0.0, apex * r]]
    };
    up.iter().chain(down.iter()).map(|&t| tri(t)).collect()
}

/// Golden-angle phyllotaxis: n seeds, the k-th at k × 137.5° and radius √(k/n) r.
fn phyllotaxis(n: u32, r: f32) -> Vec<Stroke> {
    (1..=n)
        .map(|k| {
            let p = polar(k as f32 * GOLDEN_ANGLE, r * (k as f32 / n as f32).sqrt());
            circle(p, r * 0.022)
        })
        .collect()
}

/// Pentagrams nested by φ²: each inside the pentagon at the heart of the one before.
fn nested_pentagrams(r: f32, levels: u32) -> Vec<Stroke> {
    let mut v = Vec::new();
    let (mut rr, mut rot) = (r, -PI / 2.0);
    for _ in 0..levels {
        v.extend(star(5, 2, rr, rot));
        v.push(polygon(5, rr, rot));
        rr /= PHI * PHI;
        rot += PI; // the inner pentagon points the other way
    }
    v
}

/// The square enclosure with a gate on each side (bhupura), doubled.
fn bhupura(r: f32) -> Vec<Stroke> {
    let side = |r: f32| -> Stroke {
        let (g, h, w) = (r * 0.18, r * 0.07, r * 0.07);
        let top: Stroke = vec![[-r, -r], [-g, -r], [-g, -r - h], [-g - w, -r - h], [-g - w, -r - 2.0 * h],
                               [g + w, -r - 2.0 * h], [g + w, -r - h], [g, -r - h], [g, -r], [r, -r]];
        let mut out = Vec::new();
        for q in 0..4 {
            let a = q as f32 * PI / 2.0;
            let (c, s) = (a.cos(), a.sin());
            out.extend(top.iter().map(|p| [p[0] * c - p[1] * s, p[0] * s + p[1] * c]));
        }
        out.push(out[0]);
        out
    };
    vec![side(r), side(r * 0.95)]
}

// ---------------------------------------------------------------------------- composition

struct Layer {
    strokes: Vec<Stroke>, // unit coordinates
    spin: f32,            // rad/s
}

pub struct Mandala {
    layers: Vec<Layer>, // from the bindu outward: also the beam's order
    breathe: f32,
}

impl Mandala {
    /// A new design; `kind` (0-5) picks the tradition, otherwise the seed does.
    pub fn new(seed: u64, kind: Option<u32>) -> Mandala {
        let mut rng = Rng::new(seed);
        let mut layers: Vec<(Vec<Stroke>, f32)> = Vec::new(); // (strokes, relative spin)
        let bindu = |r: f32| vec![circle([0.0, 0.0], r)];
        let pick = (rng.next() * 6.0) as u32;
        match kind.unwrap_or(pick) % 6 {
            0 => {
                // Flower of Life: seed, flower, lotus, circles
                layers.push((bindu(0.012), 0.0));
                layers.push((seed_of_life(0.16), 1.0));
                layers.push((flower_of_life(0.16, true), -0.6));
                let n = rng.pick(&[12, 18, 24]);
                layers.push((lotus(n, 0.48, 0.48 * PHI * 0.9, 0.0), 0.5));
                layers.push((vec![circle([0.0, 0.0], 0.48 * PHI * 0.92)], 0.0));
                if rng.chance(0.5) {
                    layers.push((vec![circle([0.0, 0.0], 0.48 * PHI * 0.96)], 0.0));
                }
            }
            1 => {
                // Sri Yantra: bindu, nine triangles, 8- and 16-petal lotuses, circles, bhupura
                layers.push((bindu(0.012), 0.0));
                let mut t = sri_yantra(0.36);
                t.push(circle([0.0, 0.0], 0.38));
                layers.push((t, 0.0));
                layers.push((lotus_petals(8, 0.38, 0.52, PI / 8.0), 0.6));
                layers.push((vec![circle([0.0, 0.0], 0.52)], 0.0));
                layers.push((lotus_petals(16, 0.52, 0.64, 0.0), -0.6));
                layers.push((vec![circle([0.0, 0.0], 0.68), circle([0.0, 0.0], 0.71), circle([0.0, 0.0], 0.74)], 0.0));
                layers.push((bhupura(0.8), 0.0));
            }
            2 => {
                // Metatron's Cube in a hexagon and circle, ringed with petals
                layers.push((metatrons_cube(0.13), 0.6));
                layers.push((vec![polygon(6, 0.65, PI / 6.0), circle([0.0, 0.0], 0.66)], 0.0));
                layers.push((lotus(12, 0.66, 0.66 * PHI.sqrt(), 0.0), -0.5));
                layers.push((vec![circle([0.0, 0.0], 0.86)], 0.0));
            }
            3 => {
                // Phyllotaxis: a seed head in golden-angle spirals, rings stepping by φ
                layers.push((phyllotaxis(rng.pick(&[89, 144]), 0.4), 0.4));
                layers.push((vec![circle([0.0, 0.0], 0.42)], 0.0));
                let n = rng.pick(&[13, 21]); // Fibonacci petals
                layers.push((lotus(n, 0.42, 0.42 * PHI, 0.0), -0.5));
                layers.push((vec![circle([0.0, 0.0], 0.42 * PHI * 1.02)], 0.0));
                if rng.chance(0.5) {
                    layers.push((star(n, 5, 0.42 * PHI * 1.02, 0.0), 0.3));
                }
            }
            4 => {
                // Islamic rosette: a central star, strapwork doubled, a ring of small copies
                let (n, k) = rng.pick(&[(8, 3), (10, 3), (12, 5), (16, 7), (8, 2)]);
                let r0 = 0.3;
                let mut centre: Vec<Stroke> = star(n, k, r0, 0.0);
                centre.extend(star(n, k, r0 * 0.9, 0.0));
                centre.push(polygon(n, r0 * 0.42, PI / n as f32));
                layers.push((centre, 0.5));
                layers.push((star(8, 2, r0 * PHI, PI / 8.0), -0.4)); // octagram of two squares
                let m = rng.pick(&[8, 12]);
                let ring_r = r0 * PHI * 1.55;
                let small = r0 / (PHI * PHI);
                let mut ring = Vec::new();
                for i in 0..m {
                    let a = TAU * i as f32 / m as f32;
                    let c = polar(a, ring_r);
                    for s in star(n, k, small, a) {
                        ring.push(s.iter().map(|p| [p[0] + c[0], p[1] + c[1]]).collect());
                    }
                }
                layers.push((ring, 0.3));
                layers.push((vec![circle([0.0, 0.0], ring_r + small * 1.3)], 0.0));
            }
            _ => {
                // Pentagonal: pentagrams nested by φ², a decagram, ten petals
                layers.push((bindu(0.012), 0.0));
                layers.push((nested_pentagrams(0.36, 3), 0.5));
                layers.push((vec![circle([0.0, 0.0], 0.37)], 0.0));
                layers.push((star(10, 3, 0.37 * PHI, PI / 10.0), -0.4));
                layers.push((lotus(10, 0.37 * PHI, 0.37 * PHI * 1.38, 0.0), 0.3));
                layers.push((vec![circle([0.0, 0.0], 0.37 * PHI * 1.4)], 0.0));
            }
        }
        // Scale so the outermost layer just fits, and give each layer its speed.
        let extent = layers
            .iter()
            .flat_map(|(s, _)| s.iter().flatten())
            .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
            .fold(0f32, f32::max)
            .max(1e-3);
        let speed = rng.range(0.03, 0.07) * if rng.chance(0.5) { 1.0 } else { -1.0 };
        let layers = layers
            .into_iter()
            .map(|(strokes, rel)| Layer {
                strokes: strokes.into_iter().map(|s| s.into_iter().map(|p| [p[0] / extent, p[1] / extent]).collect()).collect(),
                spin: rel * speed,
            })
            .collect();
        Mandala { layers, breathe: rng.range(0.2, 0.4) }
    }

    /// The beam path at time `t` (s) in a box of `size` px: strokes in a fixed order, from
    /// the bindu outward (so the beam's sweep doesn't jump about as layers turn),
    /// resampled to fit the point budget.
    pub fn path(&self, t: f32, size: f32) -> Option<Path> {
        let c = size / 2.0;
        let big = size * 0.47 * (1.0 + 0.015 * (t * self.breathe).sin());
        let mut strokes: Vec<Stroke> = Vec::new();
        for l in &self.layers {
            let (cs, sn) = ((l.spin * t).cos(), (l.spin * t).sin());
            for s in &l.strokes {
                strokes.push(s.iter().map(|p| [c + big * (p[0] * cs - p[1] * sn), c + big * (p[0] * sn + p[1] * cs)]).collect());
            }
        }
        ordered_path(&strokes)
    }
}
