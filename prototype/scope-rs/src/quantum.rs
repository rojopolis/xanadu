//! Atom screen saver: hydrogen orbitals.


use crate::physics::{circle, contours, lit_path, smooth, Lit, Sim, V3};
use crate::trace::{Path, Pt};

// ----------------------------------------------------------------------------- orbitals

/// Hydrogen wavefunctions (unnormalised, Bohr radii): (n, ψ(x, y, z, r)).
const ORBITALS: [(u32, fn(f32, f32, f32, f32) -> f32); 10] = [
    (1, |_, _, _, r| (-r).exp()),                                            // 1s
    (2, |_, _, _, r| (2.0 - r) * (-r / 2.0).exp()),                           // 2s
    (2, |_, _, z, r| z * (-r / 2.0).exp()),                                   // 2p z
    (2, |x, _, _, r| x * (-r / 2.0).exp()),                                   // 2p x
    (3, |_, _, _, r| (27.0 - 18.0 * r + 2.0 * r * r) * (-r / 3.0).exp()),     // 3s
    (3, |_, _, z, r| (6.0 - r) * z * (-r / 3.0).exp()),                       // 3p z
    (3, |_, _, z, r| (3.0 * z * z - r * r) * (-r / 3.0).exp()),               // 3d z²
    (3, |x, _, z, r| x * z * (-r / 3.0).exp()),                               // 3d xz
    (3, |x, y, _, r| (x * x - y * y) * (-r / 3.0).exp()),                     // 3d x²-y²
    (4, |_, _, z, r| z * (5.0 * z * z - 3.0 * r * r) * (-r / 4.0).exp()),     // 4f z³
];

const ORB_GRID: usize = 96;
const ORB_HOLD: f32 = 9.0;
const ORB_MORPH: f32 = 3.0;
const LEVELS: [(f32, f32); 4] = [(0.5, 1.4), (0.2, 1.1), (0.06, 0.85), (0.015, 0.6)]; // (fraction of peak, brightness)

/// Hydrogen's electron orbitals, 1s up to 4f, as contours of probability density on a
/// slice through the nucleus. The slice turns and tips so the lobes and nodal surfaces
/// show their shape in depth, and each orbital melts into the next.
pub struct Orbitals {
    first: usize,
}

impl Orbitals {
    pub fn new(seed: u64) -> Orbitals {
        Orbitals { first: (seed % 3) as usize }
    }
}

/// Half-width of the view for shell n, Bohr radii.
fn reach(n: u32) -> f32 {
    2.2 * (n * n) as f32 + 4.0
}

impl Sim for Orbitals {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let k = (t / (ORB_HOLD + ORB_MORPH)) as usize;
        let s = smooth((t - k as f32 * (ORB_HOLD + ORB_MORPH) - ORB_HOLD) / ORB_MORPH);
        let (a, b) = (ORBITALS[(self.first + k) % ORBITALS.len()], ORBITALS[(self.first + k + 1) % ORBITALS.len()]);
        let w = reach(a.0).powf(1.0 - s) * reach(b.0).powf(s);
        // the slice: the x-z plane, tipped by γ about x and turned by β about z
        let (beta, gamma) = (t * 0.25, 0.4 * (t * 0.13).sin());
        let e1: V3 = [beta.cos(), beta.sin(), 0.0];
        let e2: V3 = [gamma.sin() * beta.sin(), -gamma.sin() * beta.cos(), gamma.cos()];
        let cell = |i: f32| i / (ORB_GRID - 1) as f32 * 2.0 - 1.0;
        let density = |f: fn(f32, f32, f32, f32) -> f32| {
            let mut v = vec![0f32; ORB_GRID * ORB_GRID];
            for j in 0..ORB_GRID {
                for i in 0..ORB_GRID {
                    let (u, w2) = (cell(i as f32) * w, -cell(j as f32) * w);
                    let p = [u * e1[0] + w2 * e2[0], u * e1[1] + w2 * e2[1], u * e1[2] + w2 * e2[2]];
                    let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
                    v[j * ORB_GRID + i] = f(p[0], p[1], p[2], r).powi(2);
                }
            }
            let peak = v.iter().copied().fold(1e-30, f32::max);
            v.iter_mut().for_each(|x| *x /= peak);
            v
        };
        let mut v = density(a.1);
        if s > 0.0 {
            let vb = density(b.1);
            v.iter_mut().zip(vb).for_each(|(x, y)| *x = *x * (1.0 - s) + y * s);
        }
        let at = |i: f32, j: f32| -> Pt { [cell(i) * 0.95, -cell(j) * 0.95] };
        let mut out: Vec<Lit> = Vec::new();
        for (level, bright) in LEVELS {
            out.extend(contours(&v, ORB_GRID, ORB_GRID, level, at).into_iter().map(|c| (c, bright)));
        }
        out.push((circle([0.0, 0.0], 0.012, 8), 2.0));
        lit_path(&out, size)
    }
}
