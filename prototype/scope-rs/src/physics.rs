//! Physics screen savers for the vector tube, and what they share: the `Sim` interface,
//! a seeded RNG, beam paths with per-stroke brightness, fading trails, 3-D rotation, and
//! contour lines.
//!
//! Sims draw in unit coordinates: the picture box spans -1..1 both ways, y up. On a
//! vector display a stroke's brightness is the beam's dwell per unit length, so a
//! brighter stroke is just one sampled more densely.

use std::collections::{HashMap, VecDeque};
use std::f32::consts::TAU;

use crate::trace::{Path, Pt, Stroke, VEC_POINTS, VEC_SPACING};

pub const SKETCH: f32 = 2.5; // seconds for the beam to sketch a sim in

pub trait Sim {
    /// The beam path `t` s into the saver, in a picture box of `size` px.
    fn frame(&mut self, t: f32, size: f32) -> Option<Path>;
}

/// (setting value, menu label) of every physics saver, grouped as on the menu.
pub const SPACE: [(&str, &str); 5] =
    [("blackhole", "BLACK HOLE"), ("threebody", "THREE BODIES"), ("rosette", "ORBIT"), ("galaxies", "GALAXIES"), ("pulsar", "PULSAR")];
pub const CHAOS: [(&str, &str); 2] = [("lorenz", "LORENZ"), ("pendulum", "PENDULUM")];
pub const WAVES: [(&str, &str); 3] = [("chladni", "CHLADNI"), ("fields", "MAGNETS"), ("waves", "RIPPLES")];
pub const PARTICLES: [(&str, &str); 2] = [("bubble", "BUBBLE CHAMBER"), ("cloud", "CLOUD CHAMBER")];
pub const ATOMS: [(&str, &str); 2] = [("orbitals", "ORBITALS"), ("bohr", "BOHR ATOM")];

pub fn names() -> impl Iterator<Item = &'static str> {
    SPACE.iter().chain(&CHAOS).chain(&WAVES).chain(&PARTICLES).chain(&ATOMS).map(|s| s.0)
}

pub fn make(name: &str, seed: u64) -> Option<Box<dyn Sim>> {
    use crate::{blackhole, chaos, particles, quantum, space, waves};
    Some(match name {
        "blackhole" => Box::new(blackhole::BlackHole::new(seed)),
        "threebody" => Box::new(chaos::ThreeBody::new(seed)),
        "rosette" => Box::new(space::Rosette::new(seed)),
        "galaxies" => Box::new(space::Galaxies::new(seed)),
        "pulsar" => Box::new(space::Pulsar::new(seed)),
        "lorenz" => Box::new(chaos::Lorenz::new(seed)),
        "pendulum" => Box::new(chaos::Pendulum::new(seed)),
        "chladni" => Box::new(waves::Chladni::new(seed)),
        "fields" => Box::new(waves::Fields::new(seed)),
        "waves" => Box::new(waves::Ripples::new(seed)),
        "bubble" => Box::new(particles::Bubble::new(seed)),
        "cloud" => Box::new(particles::Cloud::new(seed)),
        "orbitals" => Box::new(quantum::Orbitals::new(seed)),
        "bohr" => Box::new(quantum::Bohr::new(seed)),
        _ => return None,
    })
}

// ------------------------------------------------------------------------------- randomness

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut r = Rng(seed.wrapping_mul(0x9e3779b97f4a7c15) | 1);
        for _ in 0..4 {
            r.next();
        }
        r
    }
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.next() < p
    }
    pub fn sign(&mut self) -> f32 {
        if self.chance(0.5) { 1.0 } else { -1.0 }
    }
    /// Normally distributed, mean 0, sd 1.
    pub fn normal(&mut self) -> f32 {
        let (u, v) = (self.next().max(1e-7), self.next());
        (-2.0 * u.ln()).sqrt() * (TAU * v).cos()
    }
}

// ---------------------------------------------------------------------------------- drawing

/// A stroke (unit coordinates) and its brightness, 1 normal.
pub type Lit = (Stroke, f32);

fn dist(a: Pt, b: Pt) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Strokes in unit coordinates to a beam path in a box of `size` px, each sampled densely
/// in proportion to its brightness, within the point budget.
pub fn lit_path(strokes: &[Lit], size: f32) -> Option<Path> {
    let h = size / 2.0;
    let px = |p: Pt| [h + p[0] * h, h - p[1] * h];
    let len = |s: &Stroke| s.windows(2).map(|w| dist(w[0], w[1])).sum::<f32>() * h;
    let strokes: Vec<&Lit> = strokes.iter().filter(|(s, b)| s.len() > 1 && *b > 0.0).collect();
    let want: f32 = strokes.iter().map(|(s, b)| len(s) * b.min(4.0)).sum();
    let room = VEC_POINTS.saturating_sub(2 * strokes.len()).max(VEC_POINTS / 4);
    let spacing = VEC_SPACING.max(want / room as f32);
    let mut points = Vec::new();
    for (s, b) in strokes {
        let step = spacing / b.clamp(0.05, 4.0);
        points.push(px(s[0])); // dwell where the beam lands
        let mut carry = 0.0;
        for w in s.windows(2) {
            let (a, c) = (px(w[0]), px(w[1]));
            let d = dist(a, c);
            let mut u = carry;
            while u < d {
                let f = u / d;
                points.push([a[0] + (c[0] - a[0]) * f, a[1] + (c[1] - a[1]) * f]);
                u += step;
            }
            carry = u - d;
        }
        points.push(px(s[s.len() - 1]));
    }
    (!points.is_empty()).then_some(Path { points, spacing })
}

/// Strokes reordered so the beam always moves on to the nearest one (keeping moves
/// between them short, so they don't show as a faint web).
pub fn nearest_first(mut strokes: Vec<Lit>) -> Vec<Lit> {
    let mut out = Vec::with_capacity(strokes.len());
    let mut at: Pt = [0.0, 0.0];
    while !strokes.is_empty() {
        let (i, _) = strokes
            .iter()
            .enumerate()
            .map(|(i, (s, _))| (i, dist(s[0], at)))
            .fold((0, f32::MAX), |best, x| if x.1 < best.1 { x } else { best });
        let l = strokes.swap_remove(i);
        at = l.0[l.0.len() - 1];
        out.push(l);
    }
    out
}

pub fn circle(c: Pt, r: f32, n: usize) -> Stroke {
    (0..=n).map(|i| {
        let a = TAU * i as f32 / n as f32;
        [c[0] + r * a.cos(), c[1] + r * a.sin()]
    }).collect()
}

/// The parts of a circle inside the disc of radius `rmax` round the origin.
pub fn clipped_circle(c: Pt, r: f32, rmax: f32) -> Vec<Stroke> {
    let n = ((r * 120.0) as usize).clamp(16, 360);
    let mut out = Vec::new();
    let mut cur: Stroke = Vec::new();
    for p in circle(c, r, n) {
        if p[0] * p[0] + p[1] * p[1] <= rmax * rmax {
            cur.push(p);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        // join the run that crosses the circle's start/end
        if let Some(first) = out.first_mut().filter(|f| dist(f[0], cur[cur.len() - 1]) < 1e-4) {
            cur.extend(first.drain(1..));
            *first = cur;
        } else {
            out.push(cur);
        }
    }
    out
}

/// Recent positions of something moving, drawn fading towards the tail.
pub struct Trail {
    pts: VecDeque<Pt>,
    max: usize,
}

impl Trail {
    pub fn new(max: usize) -> Trail {
        Trail { pts: VecDeque::with_capacity(max + 1), max }
    }
    pub fn push(&mut self, p: Pt) {
        self.pts.push_back(p);
        if self.pts.len() > self.max {
            self.pts.pop_front();
        }
    }
    pub fn clear(&mut self) {
        self.pts.clear();
    }
    /// The trail as `chunks` pieces, brightness `b` at the head falling off to the tail.
    pub fn lit(&self, b: f32, chunks: usize, out: &mut Vec<Lit>) {
        fading(&self.pts.iter().copied().collect::<Vec<_>>(), b, chunks, out);
    }
}

/// A line oldest point first, as `chunks` pieces, brightness `b` at the newest end
/// falling off to the oldest.
pub fn fading(pts: &[Pt], b: f32, chunks: usize, out: &mut Vec<Lit>) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let per = n.div_ceil(chunks).max(2);
    let mut i = 0;
    while i + 1 < n {
        let end = (i + per).min(n - 1);
        let f = (end as f32 / (n - 1) as f32).powf(1.6);
        out.push((pts[i..=end].to_vec(), b * f));
        i = end;
    }
}

pub type V3 = [f32; 3];

/// Rotate about the y axis (yaw), then the x axis (pitch).
pub fn rot(p: V3, yaw: f32, pitch: f32) -> V3 {
    let (cy, sy, cp, sp) = (yaw.cos(), yaw.sin(), pitch.cos(), pitch.sin());
    let (x, z) = (p[0] * cy + p[2] * sy, -p[0] * sy + p[2] * cy);
    [x, p[1] * cp - z * sp, p[1] * sp + z * cp]
}

pub fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Contour lines of a grid of values (`v[j * nx + i]`) at `level`, by marching squares,
/// joined into polylines. `at(i, j)` gives the unit coordinates of grid point (i, j)
/// (fractional along an edge).
pub fn contours(v: &[f32], nx: usize, ny: usize, level: f32, at: impl Fn(f32, f32) -> Pt) -> Vec<Stroke> {
    // Edge keys: the horizontal edge right of (i, j) is 2k, the vertical one below it 2k + 1.
    let val = |i: usize, j: usize| v[j * nx + i] - level;
    let h = |i: usize, j: usize| {
        let (a, b) = (val(i, j), val(i + 1, j));
        (2 * (j * nx + i) as u32, at(i as f32 + a / (a - b), j as f32))
    };
    let vt = |i: usize, j: usize| {
        let (a, b) = (val(i, j), val(i, j + 1));
        (2 * (j * nx + i) as u32 + 1, at(i as f32, j as f32 + a / (a - b)))
    };
    let mut pos: HashMap<u32, Pt> = HashMap::new();
    let mut segs: Vec<(u32, u32)> = Vec::new();
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let c = [val(i, j), val(i + 1, j), val(i + 1, j + 1), val(i, j + 1)];
            let case = c.iter().enumerate().fold(0, |m, (b, x)| m | ((*x > 0.0) as usize) << b);
            if case == 0 || case == 15 {
                continue;
            }
            let (top, right, bottom, left) = (|| h(i, j), || vt(i + 1, j), || h(i, j + 1), || vt(i, j));
            let pairs: Vec<((u32, Pt), (u32, Pt))> = match case {
                1 | 14 => vec![(left(), top())],
                2 | 13 => vec![(top(), right())],
                3 | 12 => vec![(left(), right())],
                4 | 11 => vec![(right(), bottom())],
                6 | 9 => vec![(top(), bottom())],
                7 | 8 => vec![(left(), bottom())],
                _ => {
                    // a saddle (5 or 10): decide by the centre
                    if (case == 5) == ((c[0] + c[1] + c[2] + c[3]) > 0.0) {
                        vec![(top(), right()), (left(), bottom())]
                    } else {
                        vec![(left(), top()), (right(), bottom())]
                    }
                }
            };
            for (a, b) in pairs {
                pos.insert(a.0, a.1);
                pos.insert(b.0, b.1);
                segs.push((a.0, b.0));
            }
        }
    }
    // Join segments that share an edge point.
    let mut by_key: HashMap<u32, Vec<usize>> = HashMap::new();
    for (n, s) in segs.iter().enumerate() {
        by_key.entry(s.0).or_default().push(n);
        by_key.entry(s.1).or_default().push(n);
    }
    let mut used = vec![false; segs.len()];
    let mut out = Vec::new();
    for start in 0..segs.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut keys: VecDeque<u32> = VecDeque::from([segs[start].0, segs[start].1]);
        for forward in [true, false] {
            loop {
                let end = if forward { *keys.back().unwrap() } else { *keys.front().unwrap() };
                let Some(&n) = by_key[&end].iter().find(|&&n| !used[n]) else { break };
                used[n] = true;
                let next = if segs[n].0 == end { segs[n].1 } else { segs[n].0 };
                if forward { keys.push_back(next) } else { keys.push_front(next) }
            }
        }
        out.push(keys.iter().map(|k| pos[k]).collect());
    }
    out
}
