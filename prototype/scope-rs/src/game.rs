//! Easter egg: Breakout on the vector tube, while a track whose title contains "breakout"
//! (any case) is playing. It plays itself until someone turns the knob or clicks; then the
//! knob moves the paddle (which sits right above it), a click serves early and a hold
//! quits. Once a person is playing, losing the ball ends the game; clearing the wall
//! brings on a faster one.

use std::collections::HashMap;
use std::sync::Arc;

use crate::card::{text_strokes, Fonts};
use crate::trace::{Pt, Stroke};

const ROWS: usize = 5;
const COLS: usize = 8;
const DETENT: f32 = 22.0; // px of paddle travel per knob detent
const SPEED: f32 = 260.0; // px/s of the ball at the start
const SPEEDUP: f32 = 1.025; // per brick
const MAX_SPEED: f32 = 560.0;
const SERVE: f64 = 1.5; // seconds before the ball serves itself
const OVER: f64 = 3.0; // seconds "GAME OVER" stays up

/// The title that starts the game.
pub fn wanted(title: &str) -> bool {
    title.to_lowercase().contains("breakout")
}

#[derive(PartialEq)]
enum State {
    Serving(f64), // since
    Playing,
    Over(f64),    // since
}

struct Debris {
    p: Pt,
    v: Pt,
    a: f32, // angle
    spin: f32,
    age: f32,
}

pub struct Game {
    fonts: Arc<Fonts>,
    text: HashMap<String, Vec<Stroke>>,
    lo: Pt, // field: the tube's clear area, in picture-box px
    hi: Pt,
    paddle: f32, // centre x
    target: f32,
    paddle_w: f32,
    paddle_y: f32,
    ball: Pt,
    vel: Pt,
    r: f32,
    bricks: Vec<([f32; 4], bool)>, // x, y, w, h; alive
    debris: Vec<Debris>,
    score: u32,
    wave: u32,
    state: State,
    autopilot: bool, // playing itself until someone takes over
}

impl Game {
    /// A game in a picture box of `size` px centred in a tube of `tube` px.
    pub fn new(fonts: Arc<Fonts>, size: f32, tube: f32, now: f64) -> Game {
        let inset = (tube - size) / 2.0;
        let m = tube * 0.05;
        let (lo, hi) = ([-inset + m, -inset + m], [size + inset - m, size + inset - m]);
        let paddle = (lo[0] + hi[0]) / 2.0;
        let mut g = Game {
            fonts, text: HashMap::new(), lo, hi, paddle, target: paddle, paddle_w: tube * 0.16,
            paddle_y: hi[1] - tube * 0.04, ball: [0.0; 2], vel: [0.0; 2], r: tube * 0.011, bricks: Vec::new(),
            debris: Vec::new(), score: 0, wave: 0, state: State::Serving(now), autopilot: true,
        };
        g.build_wall();
        g
    }

    fn build_wall(&mut self) {
        let (w, top) = (self.hi[0] - self.lo[0], self.lo[1] + (self.hi[1] - self.lo[1]) * 0.12);
        let gap = 5.0;
        let bw = (w - gap * (COLS as f32 + 1.0)) / COLS as f32;
        let bh = (self.hi[1] - self.lo[1]) * 0.045;
        self.bricks = (0..ROWS * COLS)
            .map(|i| {
                let (row, col) = (i / COLS, i % COLS);
                ([self.lo[0] + gap + col as f32 * (bw + gap), top + row as f32 * (bh + gap), bw, bh], true)
            })
            .collect();
    }

    fn speed(&self) -> f32 {
        (SPEED * (1.0 + 0.15 * self.wave as f32)).min(MAX_SPEED)
    }

    fn serve(&mut self) {
        let s = self.speed();
        self.vel = [s * 0.45, -s * 0.89];
        self.state = State::Playing;
    }

    /// Someone's playing: stop playing by itself.
    fn take_over(&mut self) {
        if self.autopilot {
            self.autopilot = false;
            self.target = self.paddle;
        }
    }

    pub fn turn(&mut self, detents: i32) {
        self.take_over();
        let half = self.paddle_w / 2.0;
        self.target = (self.target + detents as f32 * DETENT).clamp(self.lo[0] + half, self.hi[0] - half);
    }

    pub fn click(&mut self) {
        self.take_over();
        if matches!(self.state, State::Serving(_)) {
            self.serve();
        }
    }

    /// Advance by `dt`; false once the game is over and done showing it.
    pub fn update(&mut self, now: f64, dt: f32) -> bool {
        if self.autopilot && self.state == State::Playing {
            let half = self.paddle_w / 2.0;
            self.target = (self.ball[0] + half * 0.3).clamp(self.lo[0] + half, self.hi[0] - half);
        }
        self.paddle += (self.target - self.paddle) * (1.0 - (-dt * 18.0).exp());
        for d in &mut self.debris {
            d.p = [d.p[0] + d.v[0] * dt, d.p[1] + d.v[1] * dt];
            d.v[1] += 400.0 * dt;
            d.a += d.spin * dt;
            d.age += dt;
        }
        self.debris.retain(|d| d.age < 0.6);

        match self.state {
            State::Over(t) => return now - t < OVER,
            State::Serving(t) => {
                // the ball rides on the paddle until it serves
                self.ball = [self.paddle, self.paddle_y - self.r - 3.0];
                if now - t >= SERVE {
                    self.serve();
                }
                return true;
            }
            State::Playing => {}
        }

        let steps = (dt / 0.002).ceil().max(1.0) as usize;
        let h = dt / steps as f32;
        for _ in 0..steps {
            let (mut x, mut y) = (self.ball[0] + self.vel[0] * h, self.ball[1] + self.vel[1] * h);
            // walls
            if x - self.r < self.lo[0] || x + self.r > self.hi[0] {
                self.vel[0] = -self.vel[0];
                x = x.clamp(self.lo[0] + self.r, self.hi[0] - self.r);
            }
            if y - self.r < self.lo[1] {
                self.vel[1] = self.vel[1].abs();
                y = self.lo[1] + self.r;
            }
            // paddle: the further from its centre, the steeper the bounce
            let half = self.paddle_w / 2.0;
            if self.vel[1] > 0.0 && y + self.r >= self.paddle_y && y + self.r <= self.paddle_y + 8.0 && (x - self.paddle).abs() <= half + self.r {
                let off = ((x - self.paddle) / half).clamp(-1.0, 1.0);
                let s = (self.vel[0].hypot(self.vel[1])).max(self.speed());
                let a = off * 60f32.to_radians();
                self.vel = [s * a.sin(), -s * a.cos()];
                y = self.paddle_y - self.r;
            }
            // bricks
            for i in 0..self.bricks.len() {
                let ([bx, by, bw, bh], alive) = self.bricks[i];
                if !alive {
                    continue;
                }
                let (cx, cy) = (x.clamp(bx, bx + bw), y.clamp(by, by + bh));
                if (x - cx).powi(2) + (y - cy).powi(2) > self.r * self.r {
                    continue;
                }
                self.bricks[i].1 = false;
                self.score += (ROWS - i / COLS) as u32 * 10;
                // bounce off the side it hit
                let (dx, dy) = ((x - (bx + bw / 2.0)) / bw, (y - (by + bh / 2.0)) / bh);
                if dx.abs() > dy.abs() {
                    self.vel[0] = self.vel[0].abs() * dx.signum();
                } else {
                    self.vel[1] = self.vel[1].abs() * dy.signum();
                }
                let s = (self.vel[0].hypot(self.vel[1]) * SPEEDUP).min(MAX_SPEED);
                let k = s / self.vel[0].hypot(self.vel[1]);
                self.vel = [self.vel[0] * k, self.vel[1] * k];
                self.shatter([bx, by, bw, bh]);
                break;
            }
            self.ball = [x, y];
            if y - self.r > self.hi[1] {
                // lost the ball: game over for a person; playing itself, just serve again
                self.state = if self.autopilot { State::Serving(now) } else { State::Over(now) };
                return true;
            }
        }
        if self.bricks.iter().all(|b| !b.1) {
            self.wave += 1;
            self.build_wall();
            self.state = State::Serving(now);
        }
        true
    }

    fn shatter(&mut self, [x, y, w, h]: [f32; 4]) {
        let mut seed = (x * 7.0 + y * 13.0) as u32 | 1;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 1000) as f32 / 1000.0
        };
        for k in 0..6 {
            let p = [x + w * (k as f32 + 0.5) / 6.0, y + h * rnd()];
            self.debris.push(Debris {
                p, v: [(rnd() - 0.5) * 220.0, -60.0 - rnd() * 120.0], a: rnd() * 3.0, spin: (rnd() - 0.5) * 20.0, age: 0.0,
            });
        }
    }

    fn label(&mut self, out: &mut Vec<Stroke>, s: &str, c: Pt, w: f32, h: f32) {
        let key = format!("{s}|{w}|{h}");
        if !self.text.contains_key(&key) {
            let strokes = text_strokes(s, &self.fonts.title, w, h);
            self.text.insert(key.clone(), strokes);
        }
        for st in &self.text[&key] {
            out.push(st.iter().map(|p| [p[0] + c[0] - w / 2.0, p[1] + c[1] - h / 2.0]).collect());
        }
    }

    /// The frame's drawing, in picture-box px.
    pub fn strokes(&mut self, now: f64) -> Vec<Stroke> {
        let mut out: Vec<Stroke> = Vec::new();
        let rect = |x: f32, y: f32, w: f32, h: f32| vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h], [x, y]];
        // Bricks fill in row by row, from an empty outline at the bottom to solid at the top
        // (the higher, the more they're worth): hatching close enough at the top to merge.
        for (i, ([x, y, w, h], alive)) in self.bricks.iter().enumerate() {
            if !*alive {
                continue;
            }
            out.push(rect(*x, *y, *w, *h));
            let from_bottom = ROWS - 1 - i / COLS;
            let full = ((h - 2.0) / 1.6).floor() as usize;
            // steeper than linear: the glow merges even moderately dense hatching
            let f = (from_bottom as f32 / (ROWS - 1) as f32).powf(2.2);
            let lines = if from_bottom == 0 { 0 } else { ((full as f32 * f).round() as usize).max(1) };
            if lines > 0 {
                let mut hatch = Vec::new();
                for k in 0..lines {
                    let yy = y + 1.0 + (h - 2.0) * (k as f32 + 0.5) / lines as f32;
                    let (a, b) = if k % 2 == 0 { (x + 1.0, x + w - 1.0) } else { (x + w - 1.0, x + 1.0) };
                    hatch.push([a, yy]);
                    hatch.push([b, yy]);
                }
                out.push(hatch);
            }
        }
        for d in &self.debris {
            let (c, s) = (d.a.cos() * 5.0, d.a.sin() * 5.0);
            out.push(vec![[d.p[0] - c, d.p[1] - s], [d.p[0] + c, d.p[1] + s]]);
        }
        let half = self.paddle_w / 2.0;
        let ph = self.r * 1.3;
        out.push(vec![
            [self.paddle - half + ph, self.paddle_y], [self.paddle + half - ph, self.paddle_y],
            [self.paddle + half, self.paddle_y + ph / 2.0], [self.paddle + half - ph, self.paddle_y + ph],
            [self.paddle - half + ph, self.paddle_y + ph], [self.paddle - half, self.paddle_y + ph / 2.0],
            [self.paddle - half + ph, self.paddle_y],
        ]);
        if !matches!(self.state, State::Over(_)) {
            out.push((0..=16).map(|i| {
                let a = i as f32 / 16.0 * std::f32::consts::TAU;
                [self.ball[0] + self.r * a.cos(), self.ball[1] + self.r * a.sin()]
            }).collect());
        }
        let (cx, w) = ((self.lo[0] + self.hi[0]) / 2.0, self.hi[0] - self.lo[0]);
        let top = self.lo[1] + (self.hi[1] - self.lo[1]) * 0.05;
        self.label(&mut out, &format!("{}", self.score), [cx, top], w * 0.3, w * 0.05);
        let mid = (self.lo[1] + self.hi[1]) * 0.62;
        match self.state {
            State::Serving(t) if now - t < SERVE => {
                let s = if self.wave == 0 { "BREAKOUT!" } else { "FASTER!" };
                self.label(&mut out, s, [cx, mid], w * 0.6, w * 0.08);
            }
            State::Over(_) => self.label(&mut out, "GAME OVER", [cx, mid], w * 0.6, w * 0.09),
            _ => {}
        }
        if self.autopilot {
            let low = self.lo[1] + (self.hi[1] - self.lo[1]) * 0.8;
            self.label(&mut out, "TURN THE KNOB TO PLAY", [cx, low], w * 0.55, w * 0.035);
        }
        out
    }
}
