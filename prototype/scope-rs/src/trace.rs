//! Turning pictures into beam paths for the vector display.

use image::{GrayImage, Luma, RgbaImage};
use imageproc::contours::find_contours;

pub type Pt = [f32; 2];
pub type Stroke = Vec<Pt>;

pub const VEC_POINTS: usize = 24000; // most points in one vector-display frame
pub const VEC_SPACING: f32 = 1.2; // px between beam points along a stroke (at least)

/// Points of a looping beam path and their spacing (px).
#[derive(Clone)]
pub struct Path {
    pub points: Vec<Pt>,
    pub spacing: f32,
}

fn dist(a: Pt, b: Pt) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn length(s: &[Pt]) -> f32 {
    s.windows(2).map(|w| dist(w[0], w[1])).sum()
}

pub fn translate(strokes: Vec<Stroke>, dx: f32, dy: f32) -> Vec<Stroke> {
    strokes.into_iter().map(|s| s.into_iter().map(|p| [p[0] + dx, p[1] + dy]).collect()).collect()
}

/// Drop contour points on the image edge, so region outlines don't trace the frame.
fn split_at_border(c: &[Pt], w: u32, h: u32) -> Vec<Stroke> {
    let (w, h) = (w as f32, h as f32);
    let on = |p: &Pt| p[0] <= 0.0 || p[0] >= w - 1.0 || p[1] <= 0.0 || p[1] >= h - 1.0;
    if !c.iter().any(on) {
        let mut closed = c.to_vec();
        closed.push(c[0]); // closed outline
        return vec![closed];
    }
    let mut runs = Vec::new();
    let mut cur: Stroke = Vec::new();
    for p in c {
        if on(p) {
            if cur.len() > 1 {
                runs.push(std::mem::take(&mut cur));
            }
            cur.clear();
        } else {
            cur.push(*p);
        }
    }
    if cur.len() > 1 {
        runs.push(cur);
    }
    runs
}

/// Ramer-Douglas-Peucker simplification of an open polyline.
fn simplify(p: &[Pt], eps: f32) -> Stroke {
    fn seg_dist(p: Pt, a: Pt, b: Pt) -> f32 {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        if l2 == 0.0 {
            return dist(p, a);
        }
        ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / l2.sqrt()
    }
    fn rec(p: &[Pt], eps: f32, out: &mut Stroke) {
        let (a, b) = (p[0], p[p.len() - 1]);
        let (mut far, mut idx) = (0.0, 0);
        for (i, q) in p.iter().enumerate().take(p.len() - 1).skip(1) {
            let d = seg_dist(*q, a, b);
            if d > far {
                far = d;
                idx = i;
            }
        }
        if far > eps {
            rec(&p[..=idx], eps, out);
            rec(&p[idx..], eps, out);
        } else {
            out.push(b);
        }
    }
    if p.len() < 3 {
        return p.to_vec();
    }
    let mut out = vec![p[0]];
    rec(p, eps, &mut out);
    out
}

/// 5-tap binomial blur (OpenCV's GaussianBlur 5x5 with sigma 0), reflect-101 borders.
fn blur(g: &GrayImage) -> GrayImage {
    const K: [f32; 5] = [0.0625, 0.25, 0.375, 0.25, 0.0625];
    let (w, h) = (g.width() as i32, g.height() as i32);
    let refl = |i: i32, n: i32| {
        if n == 1 {
            0
        } else {
            let p = 2 * (n - 1);
            let m = i.rem_euclid(p);
            if m < n { m } else { p - m }
        }
    };
    let mut tmp = vec![0f32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            tmp[(y * w + x) as usize] =
                (0..5).map(|k| K[k] * g.get_pixel(refl(x + k as i32 - 2, w) as u32, y as u32)[0] as f32).sum();
        }
    }
    GrayImage::from_fn(w as u32, h as u32, |x, y| {
        let v: f32 = (0..5).map(|k| K[k] * tmp[(refl(y as i32 + k as i32 - 2, h) * w + x as i32) as usize]).sum();
        Luma([v.round().clamp(0.0, 255.0) as u8])
    })
}

/// numpy.percentile (linear interpolation) of all pixel values.
fn percentile(sorted: &[u8], q: f32) -> f32 {
    let pos = q / 100.0 * (sorted.len() - 1) as f32;
    let (i, f) = (pos.floor() as usize, pos.fract());
    let a = sorted[i] as f32;
    let b = sorted[(i + 1).min(sorted.len() - 1)] as f32;
    a + (b - a) * f
}

/// Outline an image as strokes, fitted and centred in a bw x bh box (px).
///
/// Outlines the regions above a few luminance quantiles (a contour map of the picture),
/// or above fixed `thresholds` (crisp for text).
pub fn trace(img: &RgbaImage, bw: f32, bh: f32, levels: usize, work_px: f32, thresholds: Option<&[f32]>) -> Vec<Stroke> {
    let (w, h) = img.dimensions();
    let work = (work_px / w.max(h) as f32).min(1.0);
    let (sw, sh) = (((w as f32 * work).round() as u32).max(1), ((h as f32 * work).round() as u32).max(1));
    let small = crate::text::resize(img, sw, sh);
    let mut gray = GrayImage::from_fn(sw, sh, |x, y| {
        let p = small.get_pixel(x, y);
        Luma([(0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round() as u8])
    });
    let ts: Vec<f32> = match thresholds {
        Some(t) => t.to_vec(),
        None => {
            gray = blur(&gray);
            let mut sorted = gray.as_raw().clone();
            sorted.sort_unstable();
            let mut t: Vec<f32> = (1..=levels)
                .map(|i| percentile(&sorted, 100.0 * i as f32 / (levels + 1) as f32).round())
                .collect();
            t.dedup();
            t
        }
    };

    let min_len = 16.0 * work * 320.0 / work_px;
    let mut strokes = Vec::new();
    for t in ts {
        let mask = GrayImage::from_fn(sw, sh, |x, y| Luma([if gray.get_pixel(x, y)[0] as f32 > t { 255 } else { 0 }]));
        for c in find_contours::<i32>(&mask) {
            let pts: Vec<Pt> = c.points.iter().map(|p| [p.x as f32, p.y as f32]).collect();
            if pts.is_empty() {
                continue;
            }
            for run in split_at_border(&pts, sw, sh) {
                let run = simplify(&run, 0.7);
                if run.len() > 1 && length(&run) >= min_len {
                    strokes.push(run);
                }
            }
        }
    }
    let scale = (bw / sw as f32).min(bh / sh as f32);
    let (ox, oy) = ((bw - sw as f32 * scale) / 2.0, (bh - sh as f32 * scale) / 2.0);
    strokes
        .into_iter()
        .map(|s| s.into_iter().map(|p| [(p[0] + 0.5) * scale + ox, (p[1] + 0.5) * scale + oy]).collect())
        .collect()
}

fn resample(p: &[Pt], spacing: f32, out: &mut Vec<Pt>) {
    let mut cum = vec![0f32];
    for w in p.windows(2) {
        cum.push(cum.last().unwrap() + dist(w[0], w[1]));
    }
    let total = *cum.last().unwrap();
    let mut seg = 0;
    let mut emit = |t: f32| {
        while seg + 1 < cum.len() - 1 && cum[seg + 1] < t {
            seg += 1;
        }
        let (a, b) = (cum[seg], cum[(seg + 1).min(cum.len() - 1)]);
        let f = if b > a { ((t - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 };
        let (p0, p1) = (p[seg], p[(seg + 1).min(p.len() - 1)]);
        out.push([p0[0] + (p1[0] - p0[0]) * f, p0[1] + (p1[1] - p0[1]) * f]);
    };
    let mut t = 0.0;
    while t < total {
        emit(t);
        t += spacing;
    }
    emit(total);
}

/// Join strokes into one looping beam path of evenly spaced points.
///
/// Keeps all `priority` strokes plus the longest others that fit the point budget,
/// orders them nearest-first, and resamples them. The beam is never blanked; moves
/// between strokes are long, fast segments that come out faint, as on a real vector display.
pub fn beam_path(strokes: Vec<Stroke>, priority: Vec<Stroke>) -> Option<Path> {
    let mut keep = priority;
    let mut total: f32 = keep.iter().map(|s| length(s)).sum();
    let mut others: Vec<(f32, Stroke)> = strokes.into_iter().map(|s| (length(&s), s)).collect();
    others.sort_by(|a, b| b.0.total_cmp(&a.0)); // longest first, within budget
    for (l, s) in others {
        if total + l > VEC_POINTS as f32 * VEC_SPACING {
            break;
        }
        keep.push(s);
        total += l;
    }
    if keep.is_empty() {
        return None;
    }
    let spacing = VEC_SPACING.max(total / VEC_POINTS as f32);

    let mut points = Vec::new();
    let mut pos = [0.0, 0.0];
    while !keep.is_empty() {
        let (mut best, mut best_d, mut rev) = (0, f32::MAX, false);
        for (i, s) in keep.iter().enumerate() {
            let (ds, de) = (dist(s[0], pos), dist(s[s.len() - 1], pos));
            if ds.min(de) < best_d {
                (best, best_d, rev) = (i, ds.min(de), de < ds);
            }
        }
        let mut s = keep.swap_remove(best);
        if rev {
            s.reverse();
        }
        points.push(s[0]); // dwell a moment where the beam lands
        resample(&s, spacing, &mut points);
        pos = s[s.len() - 1];
    }
    Some(Path { points, spacing })
}

/// Join strokes into a beam path in the order given (for drawings that change every
/// frame, where reordering would make the beam's sweep jump about), resampled evenly
/// to fit the point budget.
pub fn ordered_path(strokes: &[Stroke]) -> Option<Path> {
    let total: f32 = strokes.iter().map(|s| length(s)).sum();
    let spacing = VEC_SPACING.max(total / VEC_POINTS as f32);
    let mut points = Vec::new();
    for s in strokes.iter().filter(|s| !s.is_empty()) {
        points.push(s[0]); // dwell where the beam lands
        let mut carry = 0.0;
        for w in s.windows(2) {
            let d = dist(w[0], w[1]);
            let mut u = carry;
            while u < d {
                let f = u / d;
                points.push([w[0][0] + (w[1][0] - w[0][0]) * f, w[0][1] + (w[1][1] - w[0][1]) * f]);
                u += spacing;
            }
            carry = u - d;
        }
        points.push(s[s.len() - 1]);
    }
    (!points.is_empty()).then_some(Path { points, spacing })
}
