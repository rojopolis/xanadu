//! Space screen savers: a precessing orbit and colliding galaxies. (The black
//! hole has its own module; the three-body problem is with the chaos savers.)

use std::f32::consts::TAU;

use crate::physics::{dot, lit_path, nearest_first, rot, smooth, Lit, Rng, Sim, Trail, V3};
use crate::trace::{Path, Pt, Stroke};

// ------------------------------------------------------------------------------ rosette

const ORBIT_PERIOD: f32 = 4.0; // seconds per revolution
const ROSETTE_FOR: f32 = 60.0;

/// A planet on an orbit whose ellipse slowly turns (apsidal precession, as Mercury's does
/// under general relativity, here exaggerated), tracing a rosette round its star. The
/// planet speeds up near the star, keeping Kepler's equal areas.
pub struct Rosette {
    rng: Rng,
    p: f32,  // semi-latus rectum
    e: f32,  // eccentricity
    k: f32,  // < 1: the ellipse turns by 2π(1/k - 1) per orbit
    h: f32,  // angular momentum
    phi: f32,
    trail: Trail,
    began: f32,
    last: f32,
    next: f32,
}

impl Rosette {
    pub fn new(seed: u64) -> Rosette {
        let mut r = Rosette { rng: Rng::new(seed), p: 0.0, e: 0.0, k: 0.0, h: 0.0, phi: 0.0, trail: Trail::new(1500), began: 0.0, last: 0.0, next: 0.0 };
        r.begin(0.0);
        r
    }

    fn begin(&mut self, t: f32) {
        self.e = self.rng.range(0.35, 0.7);
        self.k = self.rng.range(0.82, 0.94);
        self.p = 0.88 * (1.0 - self.e);
        let a = self.p / (1.0 - self.e * self.e);
        let gm = (TAU / ORBIT_PERIOD).powi(2) * a.powi(3);
        self.h = (gm * self.p).sqrt();
        self.phi = self.rng.range(0.0, TAU);
        self.trail.clear();
        (self.began, self.next) = (t, t);
    }

    fn at(&self, phi: f32) -> Pt {
        let r = self.p / (1.0 + self.e * (self.k * phi).cos());
        [r * phi.cos(), r * phi.sin()]
    }
}

impl Sim for Rosette {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        if t - self.began > ROSETTE_FOR {
            self.begin(t);
        }
        let dt = (t - self.last).clamp(0.0, 0.1);
        self.last = t;
        for _ in 0..20 {
            let p = self.at(self.phi);
            self.phi += self.h / (p[0] * p[0] + p[1] * p[1]) * dt / 20.0;
        }
        if t >= self.next {
            self.next = t + 1.0 / 60.0;
            self.trail.push(self.at(self.phi));
        }
        let mut out: Vec<Lit> = Vec::new();
        self.trail.lit(1.0, 30, &mut out);
        out.push((dot([0.0, 0.0], 0.008), 4.0));
        out.push((dot(self.at(self.phi), 0.005), 4.0));
        lit_path(&out, size)
    }
}

// ----------------------------------------------------------------------------- galaxies

const GAL_SPEED: f32 = 0.18; // model time per second
const GAL_DT: f32 = 0.002;
const GAL_FOR: f32 = 9.5; // model time per encounter
const SOFT: f32 = 0.08; // gravitational softening of each galaxy's core
const GAL_SCALE: f32 = 0.42;
const ARM_PITCH: f32 = 3.1; // 1 / tan(pitch angle of about 18°)
const ARM_SPEED: f32 = 0.6; // pattern speed of the arms, radians per model time
const ARM_FADE: f32 = 1.5; // model time for the arms to give way to tides after the cores close

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot3(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> V3 {
    mul(a, 1.0 / (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-9))
}

/// Pull of a core of unit mass at `c` on a star at `p`.
fn pull(p: V3, c: V3) -> V3 {
    let d = sub(c, p);
    let r2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2] + SOFT * SOFT;
    mul(d, 1.0 / (r2 * r2.sqrt()))
}

struct Star {
    home: usize, // which galaxy it began in
    pos: V3,
    vel: V3,
    seen: [V3; 3], // where it was the last few frames, newest first
}

/// Two disc galaxies on a parabolic encounter, after Toomre & Toomre (1972): each is a
/// massive core with rings of stars, and as they swing past each other tides draw the
/// stars out into a bridge and long curving tails, as in the Antennae or the Mice. The
/// spiral arms are a density wave, as in a real disc: the stars orbit freely, and those the
/// slowly turning arm pattern passes through are the ones that shine, until the encounter
/// tears the discs apart.
pub struct Galaxies {
    rng: Rng,
    cores: [(V3, V3); 2],
    discs: [(V3, V3); 2], // each disc's plane, as two unit vectors
    close: Option<f32>, // model time the cores first came close
    stars: Vec<Star>,
    model_t: f32,
    began: f32,
    view: f32,
}

impl Galaxies {
    pub fn new(seed: u64) -> Galaxies {
        let mut g = Galaxies { rng: Rng::new(seed), cores: [([0.0; 3], [0.0; 3]); 2], discs: [([0.0; 3], [0.0; 3]); 2], close: None, stars: Vec::new(), model_t: 0.0, began: 0.0, view: 0.0 };
        g.begin(0.0);
        g
    }

    fn begin(&mut self, t: f32) {
        let rng = &mut self.rng;
        // Parabolic relative orbit in the x-y plane: pericentre q, starting d0 apart.
        let (d0, q) = (3.2, rng.range(0.5, 0.8));
        let nu = -(2.0 * q / d0 - 1.0f32).acos();
        let r = [d0 * nu.cos(), d0 * nu.sin(), 0.0];
        let v = mul([-nu.sin(), 1.0 + nu.cos(), 0.0], (2.0 / (2.0 * q)).sqrt());
        self.cores = [(mul(r, 0.5), mul(v, 0.5)), (mul(r, -0.5), mul(v, -0.5))];
        let tilt = |rng: &mut Rng, max: f32| {
            let (a, b) = (rng.range(-max, max), rng.range(0.0, TAU));
            norm([a.sin() * b.cos(), a.sin() * b.sin(), a.cos()])
        };
        let normals = [tilt(rng, 0.5), mul(tilt(rng, 1.0), rng.sign())]; // the first prograde
        self.stars.clear();
        for (g, n) in normals.iter().enumerate() {
            let e1 = norm(cross(*n, if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
            let e2 = cross(*n, e1);
            self.discs[g] = (e1, e2);
            let (c, cv) = self.cores[g];
            for _ in 0..400 {
                let radius = rng.range(0.1, 0.6);
                let speed = (radius * radius / (radius * radius + SOFT * SOFT).powf(1.5)).sqrt();
                let a = rng.range(0.0, TAU);
                let pos = add(c, add(mul(e1, radius * a.cos()), mul(e2, radius * a.sin())));
                let vel = add(cv, add(mul(e1, -speed * a.sin()), mul(e2, speed * a.cos())));
                self.stars.push(Star { home: g, pos, vel, seen: [pos; 3] });
            }
        }
        self.close = None;
        self.model_t = 0.0;
        self.began = t;
        self.view = rng.range(0.0, TAU);
    }

    /// How brightly a star shines: on one of its disc's two trailing arms, or (as the
    /// encounter tears the discs apart) wherever it is.
    fn shine(&self, s: &Star, arms: f32) -> f32 {
        let (e1, e2) = self.discs[s.home];
        let d = sub(s.pos, self.cores[s.home].0);
        let (x, y) = (dot3(d, e1), dot3(d, e2));
        let r = x.hypot(y).max(0.05);
        let phase = y.atan2(x) + ARM_PITCH * (r / 0.1).ln() - ARM_SPEED * self.model_t;
        let on_arm = ((1.0 + (2.0 * phase).cos()) / 2.0).powi(4);
        arms * on_arm + (1.0 - arms)
    }

    fn step(&mut self, dt: f32) {
        // leapfrog: kick, drift, kick
        let [(c0, v0), (c1, v1)] = self.cores;
        let a = pull(c0, c1);
        let (mut v0, mut v1) = (add(v0, mul(a, dt / 2.0)), sub(v1, mul(a, dt / 2.0)));
        let (c0n, c1n) = (add(c0, mul(v0, dt)), add(c1, mul(v1, dt)));
        for s in &mut self.stars {
            s.vel = add(s.vel, mul(add(pull(s.pos, c0), pull(s.pos, c1)), dt / 2.0));
            s.pos = add(s.pos, mul(s.vel, dt));
            s.vel = add(s.vel, mul(add(pull(s.pos, c0n), pull(s.pos, c1n)), dt / 2.0));
        }
        let a = pull(c0n, c1n);
        v0 = add(v0, mul(a, dt / 2.0));
        v1 = sub(v1, mul(a, dt / 2.0));
        self.cores = [(c0n, v0), (c1n, v1)];
    }
}

impl Sim for Galaxies {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        if self.model_t > GAL_FOR {
            self.begin(t);
        }
        let target = (t - self.began) * GAL_SPEED;
        let mut steps = 0;
        while self.model_t < target && steps < 200 {
            self.step(GAL_DT);
            self.model_t += GAL_DT;
            steps += 1;
        }
        let (yaw, pitch) = (self.view + t * 0.04, 0.9 + 0.25 * (t * 0.05).sin());
        let see = |p: V3| -> Pt {
            let q = rot(p, yaw, pitch);
            [q[0] * GAL_SCALE, q[1] * GAL_SCALE]
        };
        let gap = sub(self.cores[0].0, self.cores[1].0);
        if self.close.is_none() && dot3(gap, gap) < 1.0 {
            self.close = Some(self.model_t);
        }
        let arms = 1.0 - self.close.map_or(0.0, |c| smooth((self.model_t - c) / ARM_FADE));
        let mut out: Vec<Lit> = Vec::new();
        for i in 0..self.stars.len() {
            let b = self.shine(&self.stars[i], arms);
            let s = &mut self.stars[i];
            s.seen = [s.pos, s.seen[0], s.seen[1]];
            if b > 0.15 {
                let streak: Stroke = s.seen.iter().map(|&p| see(p)).collect();
                out.push((streak, 1.4 * b));
            }
        }
        let mut out = nearest_first(out);
        for (c, _) in &self.cores {
            out.push((dot(see(*c), 0.008), 4.0));
        }
        // a fade-out before the next encounter
        let fade = 1.0 - smooth((self.model_t - (GAL_FOR - 0.4)) / 0.4);
        for l in &mut out {
            l.1 *= fade.max(0.05);
        }
        lit_path(&out, size)
    }
}
