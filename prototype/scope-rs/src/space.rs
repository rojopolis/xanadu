//! Space screen savers: a precessing orbit, colliding galaxies, and a pulsar. (The black
//! hole has its own module; the three-body problem is with the chaos savers.)

use std::f32::consts::{PI, TAU};

use crate::physics::{circle, lit_path, nearest_first, rot, smooth, Lit, Rng, Sim, Trail, V3};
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
        out.push((circle([0.0, 0.0], 0.035, 16), 2.0));
        for i in 0..8 {
            let a = i as f32 * TAU / 8.0 + t * 0.2;
            out.push((vec![[0.05 * a.cos(), 0.05 * a.sin()], [0.085 * a.cos(), 0.085 * a.sin()]], 1.2));
        }
        out.push((circle(self.at(self.phi), 0.018, 12), 2.5));
        lit_path(&out, size)
    }
}

// ----------------------------------------------------------------------------- galaxies

const GAL_SPEED: f32 = 0.18; // model time per second
const GAL_DT: f32 = 0.002;
const GAL_FOR: f32 = 9.5; // model time per encounter
const SOFT: f32 = 0.08; // gravitational softening of each galaxy's core
const GAL_SCALE: f32 = 0.42;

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
    pos: V3,
    vel: V3,
    seen: [V3; 3], // where it was the last few frames, newest first
}

/// Two disc galaxies on a parabolic encounter, after Toomre & Toomre (1972): each is a
/// massive core with rings of stars, and as they swing past each other tides draw the
/// stars out into a bridge and long curving tails, as in the Antennae or the Mice.
pub struct Galaxies {
    rng: Rng,
    cores: [(V3, V3); 2],
    stars: Vec<Star>,
    model_t: f32,
    began: f32,
    view: f32,
}

impl Galaxies {
    pub fn new(seed: u64) -> Galaxies {
        let mut g = Galaxies { rng: Rng::new(seed), cores: [([0.0; 3], [0.0; 3]); 2], stars: Vec::new(), model_t: 0.0, began: 0.0, view: 0.0 };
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
            let (c, cv) = self.cores[g];
            for ring in 0..6 {
                let radius = 0.15 + 0.09 * ring as f32;
                let speed = (radius * radius / (radius * radius + SOFT * SOFT).powf(1.5)).sqrt();
                let count = 10 + 6 * ring;
                let off = rng.range(0.0, TAU);
                for i in 0..count {
                    let a = off + TAU * i as f32 / count as f32;
                    let pos = add(c, add(mul(e1, radius * a.cos()), mul(e2, radius * a.sin())));
                    let vel = add(cv, add(mul(e1, -speed * a.sin()), mul(e2, speed * a.cos())));
                    self.stars.push(Star { pos, vel, seen: [pos; 3] });
                }
            }
        }
        self.model_t = 0.0;
        self.began = t;
        self.view = rng.range(0.0, TAU);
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
        let mut out: Vec<Lit> = Vec::new();
        for s in &mut self.stars {
            s.seen = [s.pos, s.seen[0], s.seen[1]];
            let streak: Stroke = s.seen.iter().map(|&p| see(p)).collect();
            out.push((streak, 1.4));
        }
        let mut out = nearest_first(out);
        for (c, _) in &self.cores {
            out.push((circle(see(*c), 0.02, 12), 2.5));
        }
        // a fade-out before the next encounter
        let fade = 1.0 - smooth((self.model_t - (GAL_FOR - 0.4)) / 0.4);
        for l in &mut out {
            l.1 *= fade.max(0.05);
        }
        lit_path(&out, size)
    }
}

// ------------------------------------------------------------------------------- pulsar

const PULSE: f32 = 4.0; // seconds per rotation
const STAR: f32 = 0.1;
const MAG_TILT: f32 = 0.87; // magnetic axis from the spin axis (50°)
const VIEW_TILT: f32 = 0.61; // spin axis tipped towards us (35°)
const BEAM: f32 = 0.2; // beam half-angle

/// A pulsar: a spinning neutron star whose magnetic axis is tilted from its spin axis,
/// caged in dipole field lines, with radio beams along the magnetic poles sweeping round
/// like a lighthouse. When a beam sweeps across us the star flashes.
pub struct Pulsar {
    yaw: f32,
}

impl Pulsar {
    pub fn new(seed: u64) -> Pulsar {
        Pulsar { yaw: Rng::new(seed).range(-0.3, 0.3) }
    }
}

impl Sim for Pulsar {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let spin = TAU * t / PULSE;
        // magnetic frame (axis y) -> star frame (tilted about z) -> spinning -> view
        let tilt = |p: V3| {
            let (c, s) = (MAG_TILT.cos(), MAG_TILT.sin());
            [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
        };
        let view = |p: V3| rot(rot(p, spin, 0.0), self.yaw, VIEW_TILT);
        let mag = |p: V3| view(tilt(p));
        let flat = |p: V3| -> Pt { [p[0], p[1]] };
        let mut out: Vec<Lit> = Vec::new();

        // dipole field lines r = L sin²θ, in planes round the magnetic axis
        let line = |l: f32, az: f32, from: f32, to: f32| -> Stroke {
            (0..=60)
                .filter_map(|i| {
                    let th = from + (to - from) * i as f32 / 60.0;
                    let r = l * th.sin().powi(2);
                    (r < 1.4).then(|| flat(mag([r * th.sin() * az.cos(), r * th.cos(), r * th.sin() * az.sin()])))
                })
                .collect()
        };
        for l in [0.3, 0.5, 0.75] {
            let th0 = (STAR / l).sqrt().asin();
            for k in 0..4 {
                out.push((line(l, k as f32 * TAU / 4.0, th0, PI - th0), 0.7));
            }
        }
        for l in [1.8, 3.5] {
            let th0 = (STAR / l).sqrt().asin();
            for k in 0..4 {
                let az = k as f32 * TAU / 4.0 + 0.4;
                out.push((line(l, az, th0, 0.9), 0.6));
                out.push((line(l, az, PI - th0, PI - 0.9), 0.6));
            }
        }
        // the beams: cones along the magnetic axis
        let mut flash: f32 = 0.0;
        for pole in [1.0f32, -1.0] {
            let axis = mag([0.0, pole, 0.0]);
            flash = flash.max(smooth((axis[2] - (BEAM * 1.6).cos()) / (1.0 - (BEAM * 1.6).cos())));
            let rim = |a: f32, r: f32| mag([r * BEAM.tan() * a.cos(), pole * r, r * BEAM.tan() * a.sin()]);
            for k in 0..4 {
                let a = k as f32 * TAU / 4.0;
                out.push((vec![flat(rim(a, STAR * 1.2)), flat(rim(a, 1.3))], 1.4));
            }
            out.push(((0..=32).map(|i| flat(rim(i as f32 * TAU / 32.0, 1.0))).collect(), 1.4));
        }
        // the star: a wireframe sphere turning with it, flashing as a beam passes us
        let sphere = |lat: f32, lon: f32| flat(view([STAR * lat.cos() * lon.cos(), STAR * lat.sin(), STAR * lat.cos() * lon.sin()]));
        for lat in [-0.6f32, 0.0, 0.6] {
            out.push(((0..=24).map(|i| sphere(lat, i as f32 * TAU / 24.0)).collect(), 0.8));
        }
        for k in 0..4 {
            let lon = k as f32 * PI / 4.0;
            out.push(((0..=24).map(|i| sphere(-PI / 2.0 + PI * i as f32 / 24.0, lon)).collect(), 0.8));
        }
        out.push((circle([0.0, 0.0], STAR, 32), 1.5 + 5.0 * flash));
        if flash > 0.02 {
            out.push((circle([0.0, 0.0], STAR * (1.5 + 2.5 * flash), 40), 2.0 * flash));
        }
        lit_path(&out, size)
    }
}
