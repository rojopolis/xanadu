//! Chaos screen savers: the Lorenz attractor, a double pendulum, and three bodies under
//! gravity. Each shows sensitivity to initial conditions: twins started a hair apart
//! move as one, then go their own ways.

use std::collections::VecDeque;
use std::f32::consts::PI;

use crate::physics::{circle, fading, lit_path, rot, Lit, Rng, Sim, Trail, V3};
use crate::trace::{Path, Pt};

/// One fourth-order Runge-Kutta step of `y' = f(y)`.
fn rk4<const N: usize>(y: &mut [f64; N], dt: f64, f: impl Fn(&[f64; N]) -> [f64; N]) {
    let add = |a: &[f64; N], k: &[f64; N], h: f64| std::array::from_fn(|i| a[i] + k[i] * h);
    let k1 = f(y);
    let k2 = f(&add(y, &k1, dt / 2.0));
    let k3 = f(&add(y, &k2, dt / 2.0));
    let k4 = f(&add(y, &k3, dt));
    for i in 0..N {
        y[i] += dt / 6.0 * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
    }
}

// ------------------------------------------------------------------------------- Lorenz

const LORENZ_SPEED: f64 = 0.5; // model time per second
const LORENZ_DT: f64 = 0.004;
const LORENZ_TRAIL: usize = 2600; // steps of trail (about 10 model time units)

fn lorenz(p: &[f64; 3]) -> [f64; 3] {
    let (s, r, b) = (10.0, 28.0, 8.0 / 3.0);
    [s * (p[1] - p[0]), p[0] * (r - p[2]) - p[1], p[0] * p[1] - b * p[2]]
}

/// Two trajectories on the Lorenz attractor, started 10⁻⁵ apart: one line for the first
/// half minute or so, then two, on opposite wings as often as not. The attractor turns
/// slowly so its butterfly shape reads in depth.
pub struct Lorenz {
    twins: [[f64; 3]; 2],
    trails: [VecDeque<V3>; 2],
    model_t: f64,
    yaw: f32,
}

impl Lorenz {
    pub fn new(seed: u64) -> Lorenz {
        let mut rng = Rng::new(seed);
        let mut p = [rng.range(-5.0, 5.0) as f64, rng.range(-5.0, 5.0) as f64, rng.range(15.0, 30.0) as f64];
        for _ in 0..(20.0 / LORENZ_DT) as usize {
            rk4(&mut p, LORENZ_DT, lorenz); // settle onto the attractor
        }
        // start with a trail already drawn, the twins as one
        let mut trail = VecDeque::new();
        for _ in 0..LORENZ_TRAIL * 3 / 4 {
            rk4(&mut p, LORENZ_DT, lorenz);
            trail.push_back([p[0] as f32, p[2] as f32 - 25.0, p[1] as f32]);
        }
        let twin = [p[0] + 1e-5, p[1], p[2]];
        Lorenz { twins: [p, twin], trails: [trail.clone(), trail], model_t: 0.0, yaw: rng.range(0.0, PI * 2.0) }
    }
}

impl Sim for Lorenz {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let target = t as f64 * LORENZ_SPEED;
        let mut steps = 0;
        while self.model_t < target && steps < 2000 {
            for (p, trail) in self.twins.iter_mut().zip(&mut self.trails) {
                rk4(p, LORENZ_DT, lorenz);
                trail.push_back([p[0] as f32, p[2] as f32 - 25.0, p[1] as f32]); // z up
                if trail.len() > LORENZ_TRAIL {
                    trail.pop_front();
                }
            }
            self.model_t += LORENZ_DT;
            steps += 1;
        }
        let yaw = self.yaw + t * 0.07;
        let view = |p: &V3| -> Pt {
            let q = rot(*p, yaw, 0.2);
            [q[0] / 27.0, q[1] / 27.0]
        };
        let mut out: Vec<Lit> = Vec::new();
        for (trail, b) in self.trails.iter().zip([1.0, 0.8]) {
            let pts: Vec<Pt> = trail.iter().map(view).collect();
            fading(&pts, b, 12, &mut out);
            if let Some(&head) = pts.last() {
                out.push((circle(head, 0.018, 12), 2.5));
            }
        }
        lit_path(&out, size)
    }
}

// ---------------------------------------------------------------------------- pendulum

const ARM: f32 = 0.46; // each arm, unit coordinates
const G: f64 = 9.0; // so a small swing takes about 2 s
const PEND_DT: f64 = 0.002;
const TRAIL_EVERY: f64 = 1.0 / 60.0;

fn pendulum(s: &[f64; 4]) -> [f64; 4] {
    // equal masses and arms of length 1: θ1, θ2, ω1, ω2
    let (t1, t2, w1, w2) = (s[0], s[1], s[2], s[3]);
    let d = t1 - t2;
    let den = 3.0 - (2.0 * d).cos();
    let a1 = (-3.0 * G * t1.sin() - G * (t1 - 2.0 * t2).sin() - 2.0 * d.sin() * (w2 * w2 + w1 * w1 * d.cos())) / den;
    let a2 = 2.0 * d.sin() * (2.0 * w1 * w1 + 2.0 * G * t1.cos() + w2 * w2 * d.cos()) / den;
    [w1, w2, a1, a2]
}

/// Three double pendulums released a thousandth of a radian apart, each tip leaving a
/// fading trail. They swing together for a few seconds, then scatter.
pub struct Pendulum {
    rng: Rng,
    swings: Vec<([f64; 4], Trail)>,
    model_t: f64,
    next_trail: f64,
    started: f64,
}

impl Pendulum {
    pub fn new(seed: u64) -> Pendulum {
        let mut p = Pendulum { rng: Rng::new(seed), swings: Vec::new(), model_t: 0.0, next_trail: 0.0, started: 0.0 };
        p.release();
        p
    }

    fn release(&mut self) {
        let (t1, t2) = (self.rng.range(1.7, 2.6) as f64 * self.rng.sign() as f64, self.rng.range(1.5, 3.0) as f64);
        self.swings = (0..3).map(|i| ([t1 + i as f64 * 1e-3, t2, 0.0, 0.0], Trail::new(150))).collect();
        self.started = self.model_t;
    }
}

impl Sim for Pendulum {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        if self.model_t - self.started > 45.0 {
            self.release();
        }
        let mut steps = 0;
        while self.model_t < t as f64 && steps < 2000 {
            for (s, _) in &mut self.swings {
                rk4(s, PEND_DT, pendulum);
            }
            self.model_t += PEND_DT;
            steps += 1;
            if self.model_t >= self.next_trail {
                self.next_trail = self.model_t + TRAIL_EVERY;
                for (s, trail) in &mut self.swings {
                    trail.push(tips(s).1);
                }
            }
        }
        let pivot: Pt = [0.0, 0.05];
        let mut out: Vec<Lit> = vec![(circle(pivot, 0.015, 10), 1.5)];
        for (s, trail) in &self.swings {
            trail.lit(1.0, 8, &mut out);
            let (a, b) = tips(s);
            out.push((vec![pivot, a, b], 0.9));
            out.push((circle(a, 0.022, 12), 1.5));
            out.push((circle(b, 0.028, 14), 2.0));
        }
        lit_path(&out, size)
    }
}

/// Where the middle joint and the tip are.
fn tips(s: &[f64; 4]) -> (Pt, Pt) {
    let (t1, t2) = (s[0] as f32, s[1] as f32);
    let a = [ARM * t1.sin(), 0.05 - ARM * t1.cos()];
    (a, [a[0] + ARM * t2.sin(), a[1] - ARM * t2.cos()])
}

// -------------------------------------------------------------------------- three bodies

#[derive(Clone, Copy, PartialEq)]
enum Orbit {
    FigureEight, // Chenciner & Montgomery's choreography: three stars chasing round one curve
    Pythagorean, // masses 3, 4, 5 at rest on a 3-4-5 triangle: chaos, then an ejection
}

/// Three stars: alternately the figure-eight choreography and Burrau's Pythagorean
/// problem, which tangles for a minute and then flings one star away.
pub struct ThreeBody {
    orbit: Orbit,
    mass: [f64; 3],
    state: [f64; 12], // x, y, vx, vy for each
    trails: Vec<Trail>,
    model_t: f64,
    real_t: f32, // seconds since this orbit began
    last: f32,
    next_trail: f32,
}

impl ThreeBody {
    pub fn new(seed: u64) -> ThreeBody {
        let orbit = if seed % 2 == 0 { Orbit::FigureEight } else { Orbit::Pythagorean };
        let mut b = ThreeBody { orbit, mass: [1.0; 3], state: [0.0; 12], trails: Vec::new(), model_t: 0.0, real_t: 0.0, last: 0.0, next_trail: 0.0 };
        b.begin(orbit);
        b
    }

    fn begin(&mut self, orbit: Orbit) {
        self.orbit = orbit;
        let (mass, state) = match orbit {
            Orbit::FigureEight => {
                let (x, y, vx, vy) = (0.97000436, -0.24308753, -0.93240737, -0.86473146);
                ([1.0; 3], [x, y, -vx / 2.0, -vy / 2.0, -x, -y, -vx / 2.0, -vy / 2.0, 0.0, 0.0, vx, vy])
            }
            Orbit::Pythagorean => ([3.0, 4.0, 5.0], [1.0, 3.0, 0.0, 0.0, -2.0, -1.0, 0.0, 0.0, 1.0, -1.0, 0.0, 0.0]),
        };
        (self.mass, self.state) = (mass, state);
        let keep = if orbit == Orbit::FigureEight { 440 } else { 200 };
        self.trails = (0..3).map(|_| Trail::new(keep)).collect();
        (self.model_t, self.real_t, self.next_trail) = (0.0, 0.0, 0.0);
    }

    fn scale(&self) -> f32 {
        if self.orbit == Orbit::FigureEight { 0.78 } else { 0.21 }
    }

    fn accel(&self, s: &[f64; 12]) -> [f64; 12] {
        let mut d = [0.0; 12];
        for i in 0..3 {
            d[4 * i] = s[4 * i + 2];
            d[4 * i + 1] = s[4 * i + 3];
            for j in 0..3 {
                if i != j {
                    let (dx, dy) = (s[4 * j] - s[4 * i], s[4 * j + 1] - s[4 * i + 1]);
                    let r2 = dx * dx + dy * dy + 1e-6;
                    let f = self.mass[j] / (r2 * r2.sqrt());
                    d[4 * i + 2] += f * dx;
                    d[4 * i + 3] += f * dy;
                }
            }
        }
        d
    }

    /// Where the stars are, unit coordinates.
    fn positions(&self) -> [Pt; 3] {
        let k = self.scale();
        std::array::from_fn(|i| [self.state[4 * i] as f32 * k, self.state[4 * i + 1] as f32 * k])
    }

    fn closest(&self) -> f64 {
        let s = &self.state;
        let d = |i: usize, j: usize| ((s[4 * i] - s[4 * j]).powi(2) + (s[4 * i + 1] - s[4 * j + 1]).powi(2)).sqrt();
        d(0, 1).min(d(1, 2)).min(d(0, 2))
    }
}

impl Sim for ThreeBody {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let dt_real = (t - self.last).clamp(0.0, 0.1);
        self.last = t;
        self.real_t += dt_real;
        let speed = if self.orbit == Orbit::FigureEight { 0.9 } else { 1.1 };
        let target = self.real_t as f64 * speed;
        let mut steps = 0;
        while self.model_t < target && steps < 20000 {
            // shorter steps in close encounters
            let dt = (0.002 * (self.closest() / 0.5).powf(1.5).min(1.0)).max(2e-6);
            let mut s = self.state;
            rk4(&mut s, dt, |y| self.accel(y));
            self.state = s;
            self.model_t += dt;
            steps += 1;
        }
        let pos = self.positions();
        if self.real_t >= self.next_trail {
            self.next_trail = self.real_t + 1.0 / 60.0;
            for (trail, p) in self.trails.iter_mut().zip(pos) {
                trail.push(p);
            }
        }
        let gone = pos.iter().any(|p| p[0].hypot(p[1]) > 1.4);
        match self.orbit {
            Orbit::FigureEight if self.real_t > 50.0 => self.begin(Orbit::Pythagorean),
            Orbit::Pythagorean if gone || self.real_t > 100.0 => self.begin(Orbit::FigureEight),
            _ => {}
        }
        let pos = self.positions();
        let mut out: Vec<Lit> = Vec::new();
        for i in 0..3 {
            self.trails[i].lit(1.0, 10, &mut out);
            out.push((circle(pos[i], 0.02 * (self.mass[i] as f32).cbrt(), 14), 2.2));
        }
        lit_path(&out, size)
    }
}
