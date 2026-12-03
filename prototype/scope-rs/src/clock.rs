//! Screen saver: a digital clock drifting around the vector tube, bouncing off its edges.
//! The time is in outlined seven-segment digits (12-hour, colon blinking with the
//! seconds), the date in small traced type beneath. Should it ever go exactly into a
//! corner, it explodes, and a new clock is sketched in somewhere else.

use std::sync::Arc;

use crate::card::{text_strokes, Fonts};
use crate::trace::{ordered_path, translate, Path, Pt, Stroke};

pub const SKETCH: f32 = 1.5; // seconds for the beam to sketch the clock in
const SPEED: f32 = 14.0; // px/s of drift
const MARGIN: f32 = 0.02; // of the tube, kept clear of its rounded edge
const SLANT: f32 = 0.08; // italic shear of the digits
const CORNER: f32 = 4.0; // px: both edges hit within this counts as the corner
pub const BOOM: f32 = 2.5; // seconds the explosion takes

//                a     b     c     d     e     f     g
const DIGITS: [[bool; 7]; 10] = [
    [true, true, true, true, true, true, false],      // 0
    [false, true, true, false, false, false, false],  // 1
    [true, true, false, true, true, false, true],     // 2
    [true, true, true, true, false, false, true],     // 3
    [false, true, true, false, false, true, true],    // 4
    [true, false, true, true, false, true, true],     // 5
    [true, false, true, true, true, true, true],      // 6
    [true, true, true, false, false, false, false],   // 7
    [true, true, true, true, true, true, true],       // 8
    [true, true, true, true, false, true, true],      // 9
];

/// One LED-style segment outline from a to b (horizontal or vertical), t thick, pointed ends.
fn segment(a: Pt, b: Pt, t: f32) -> Stroke {
    let h = t / 2.0;
    if a[1] == b[1] {
        let (x0, x1, y) = (a[0], b[0], a[1]);
        vec![[x0, y], [x0 + h, y - h], [x1 - h, y - h], [x1, y], [x1 - h, y + h], [x0 + h, y + h], [x0, y]]
    } else {
        let (y0, y1, x) = (a[1], b[1], a[0]);
        vec![[x, y0], [x + h, y0 + h], [x + h, y1 - h], [x, y1], [x - h, y1 - h], [x - h, y0 + h], [x, y0]]
    }
}

/// Seven-segment digit `d` with its top left at (x, y), w wide and 2w tall.
fn digit(d: usize, x: f32, y: f32, w: f32) -> Vec<Stroke> {
    let t = w * 0.2;
    let g = t * 0.35; // gap between segments
    let (l, r, top, mid, bot) = (x, x + w, y, y + w, y + 2.0 * w);
    let segs = [
        ([l + g, top], [r - g, top]),
        ([r, top + g], [r, mid - g]),
        ([r, mid + g], [r, bot - g]),
        ([l + g, bot], [r - g, bot]),
        ([l, mid + g], [l, bot - g]),
        ([l, top + g], [l, mid - g]),
        ([l + g, mid], [r - g, mid]),
    ];
    DIGITS[d]
        .iter()
        .zip(segs)
        .filter(|(on, _)| **on)
        .map(|(_, (a, b))| segment(a, b, t))
        .collect()
}

fn diamond(c: Pt, s: f32) -> Stroke {
    vec![[c[0], c[1] - s], [c[0] + s, c[1]], [c[0], c[1] + s], [c[0] - s, c[1]], [c[0], c[1] - s]]
}

pub struct Clock {
    fonts: Arc<Fonts>,
    pos: Pt,
    vel: Pt,
    size: Pt,                             // last drawn width and height
    date: Option<(String, Vec<Stroke>)>, // traced once a day
    seed: u64,
    boom: Option<f32>,  // seconds into an explosion
    reborn: bool,       // a new clock since the last path (sketch it in afresh)
}

struct Now {
    hour: u32,
    min: u32,
    sec: u32,
    date: String,
}

fn local_now() -> Now {
    const DAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
    const MONTHS: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        Now {
            hour: tm.tm_hour as u32,
            min: tm.tm_min as u32,
            sec: tm.tm_sec as u32,
            date: format!("{} {} {}", DAYS[tm.tm_wday as usize % 7], MONTHS[tm.tm_mon as usize % 12], tm.tm_mday),
        }
    }
}

impl Clock {
    pub fn new(fonts: Arc<Fonts>, seed: u64, size: f32) -> Clock {
        let mut c = Clock {
            fonts, pos: [0.0; 2], vel: [0.0; 2], size: [0.0; 2], date: None, seed, boom: None, reborn: false,
        };
        c.spawn(size);
        c
    }

    fn spawn(&mut self, size: f32) {
        self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let a = (self.seed >> 33) as f32 / (1u64 << 31) as f32 * std::f32::consts::TAU;
        let (sx, sy) = (a.cos(), a.sin());
        // keep the drift diagonal-ish so it covers the tube
        self.vel = [SPEED * sx.signum() * sx.abs().max(0.45), SPEED * sy.signum() * sy.abs().max(0.45)];
        let f = ((self.seed >> 13) & 0xffff) as f32 / 65535.0;
        self.pos = [size * (0.05 + 0.3 * f), size * (0.15 + 0.4 * (1.0 - f))];
    }

    /// Head for the top left corner, about `secs` away (to see the explosion).
    pub fn aim_at_corner(&mut self, size: f32, tube: f32, secs: f32) {
        let lo = -(tube - size) / 2.0 + tube * MARGIN;
        self.vel = [-SPEED * 0.7071, -SPEED * 0.7071];
        self.pos = [lo - self.vel[0] * secs, lo - self.vel[1] * secs];
    }

    /// An explosion under way: its progress (0-1) and centre (picture-box px).
    pub fn explosion(&self) -> Option<(f32, Pt)> {
        self.boom.map(|t| ((t / BOOM).min(1.0), [self.pos[0] + self.size[0] / 2.0, self.pos[1] + self.size[1] / 2.0]))
    }

    /// Whether a new clock appeared since the last call (it should be sketched in afresh).
    pub fn take_reborn(&mut self) -> bool {
        std::mem::take(&mut self.reborn)
    }

    /// The clock's beam path after `dt` more seconds of drift, sized for a picture box of
    /// `size` px and bouncing off the edges of the whole tube, `tube` px square around it.
    pub fn path(&mut self, dt: f32, size: f32, tube: f32) -> Option<Path> {
        let now = local_now();
        let w = size * 0.11; // digit width; digits are 2w tall
        let pitch = w * 1.45;
        let hour = match now.hour % 12 {
            0 => 12,
            h => h,
        };
        let mut x = 0.0;
        let mut strokes = Vec::new();
        if hour >= 10 {
            strokes.extend(digit(1, x, 0.0, w));
            x += pitch;
        }
        strokes.extend(digit((hour % 10) as usize, x, 0.0, w));
        x += pitch;
        if now.sec % 2 == 0 {
            let cx = x - pitch / 2.0 + w * 0.75; // midway between the hour and the minutes
            strokes.push(diamond([cx, w * 0.6], w * 0.12));
            strokes.push(diamond([cx, w * 1.4], w * 0.12));
        }
        x += w * 0.5;
        strokes.extend(digit((now.min / 10) as usize, x, 0.0, w));
        x += pitch;
        strokes.extend(digit((now.min % 10) as usize, x, 0.0, w));
        let width = x + w;
        // italic: lean the digits right
        for s in &mut strokes {
            for p in s.iter_mut() {
                p[0] += (2.0 * w - p[1]) * SLANT;
            }
        }
        let suffix = if now.hour < 12 { "AM" } else { "PM" };
        let label = format!("{}  {}", now.date, suffix);
        if self.date.as_ref().is_none_or(|d| d.0 != label) {
            let strokes = text_strokes(&label, &self.fonts.title, width, w * 0.5);
            self.date = Some((label, strokes));
        }
        let height = 2.0 * w + w * 0.85;
        strokes.extend(translate(self.date.as_ref().unwrap().1.clone(), 0.0, 2.0 * w + w * 0.3));

        self.size = [width + 2.0 * w * SLANT, height];

        // An explosion holds the clock where it was; afterwards a new one appears.
        if let Some(t) = &mut self.boom {
            *t += dt;
            if *t >= BOOM {
                self.boom = None;
                self.reborn = true;
                self.spawn(size);
            }
            return ordered_path(&translate(strokes, self.pos[0], self.pos[1]));
        }

        // Drift, bouncing off the tube's edges (coordinates are relative to the picture box,
        // which sits centred in the tube). Allow for the italic lean on the right.
        let inset = (tube - size) / 2.0;
        let (lo, far) = (-inset + tube * MARGIN, size + inset - tube * MARGIN);
        let hi = [far - self.size[0], far - self.size[1]];
        let mut bounced = [false; 2];
        for k in 0..2 {
            self.pos[k] += self.vel[k] * dt;
            if self.pos[k] < lo {
                self.pos[k] = lo + (lo - self.pos[k]);
                self.vel[k] = self.vel[k].abs();
                bounced[k] = true;
            } else if self.pos[k] > hi[k] {
                self.pos[k] = hi[k] - (self.pos[k] - hi[k]);
                self.vel[k] = -self.vel[k].abs();
                bounced[k] = true;
            }
            self.pos[k] = self.pos[k].clamp(lo, hi[k].max(lo));
        }
        // Into a corner: one edge hit with the other within CORNER px of its own.
        let near = |k: usize| self.pos[k] - lo <= CORNER || hi[k] - self.pos[k] <= CORNER;
        if (bounced[0] && near(1)) || (bounced[1] && near(0)) {
            self.boom = Some(0.0);
        }
        ordered_path(&translate(strokes, self.pos[0], self.pos[1]))
    }
}
