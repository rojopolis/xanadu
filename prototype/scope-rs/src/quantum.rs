//! Atom screen savers: hydrogen orbitals, and the classic Bohr-Rutherford atom.

use std::f32::consts::{PI, TAU};

use crate::physics::{circle, contours, fading, lit_path, rot, smooth, Lit, Rng, Sim, V3};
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

// ---------------------------------------------------------------------------------- Bohr

const SHELL: f32 = 0.82;
const INCLINE: f32 = 1.3; // each orbit's tilt out of the picture (75°)

/// The atom of the 1950s logos: a nucleus of protons and neutrons with electrons on
/// tilted circular orbits, turning slowly in 3-D so the ellipses open and close. Not how
/// atoms are, but how they were drawn.
pub struct Bohr {
    nucleus: Vec<V3>,
    electrons: Vec<(f32, f32, f32)>, // orbit rotation about the view axis, phase, speed
}

impl Bohr {
    pub fn new(seed: u64) -> Bohr {
        let mut rng = Rng::new(seed);
        let mut nucleus: Vec<V3> = Vec::new();
        while nucleus.len() < 12 {
            let p = [rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)];
            let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            let p = [p[0] * 0.065, p[1] * 0.065, p[2] * 0.065];
            if r <= 1.0 && nucleus.iter().all(|q| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt() > 0.042) {
                nucleus.push(p);
            }
        }
        let n = if rng.chance(0.5) { 3 } else { 4 };
        let electrons = (0..n).map(|k| (k as f32 * PI / n as f32, rng.range(0.0, TAU), rng.range(1.8, 2.6))).collect();
        Bohr { nucleus, electrons }
    }
}

impl Sim for Bohr {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        let (yaw, pitch) = (t * 0.12, 0.3 * (t * 0.07).sin());
        let see = |p: V3| -> Pt {
            let q = rot(p, yaw, pitch);
            [q[0], q[1]]
        };
        // a point at angle a on the orbit turned `spin` about the view axis
        let orbit = |spin: f32, a: f32| -> V3 {
            let (x, y, z) = (SHELL * a.cos(), SHELL * a.sin() * INCLINE.cos(), SHELL * a.sin() * INCLINE.sin());
            [x * spin.cos() - y * spin.sin(), x * spin.sin() + y * spin.cos(), z]
        };
        let mut out: Vec<Lit> = Vec::new();
        for &(spin, phase, speed) in &self.electrons {
            out.push(((0..=96).map(|i| see(orbit(spin, i as f32 * TAU / 96.0))).collect(), 0.45));
            let a = phase + speed * t;
            let tail: Vec<Pt> = (0..=24).map(|i| see(orbit(spin, a - 1.0 + i as f32 / 24.0))).collect();
            fading(&tail, 1.6, 6, &mut out);
            out.push((circle(see(orbit(spin, a)), 0.025, 12), 2.5));
        }
        // the nucleus, jiggling a little
        for (i, p) in self.nucleus.iter().enumerate() {
            let j = 0.004 * (t * 7.0 + i as f32 * 2.3).sin();
            out.push((circle(see([p[0] + j, p[1] - j, p[2]]), 0.026, 12), 1.0));
        }
        lit_path(&out, size)
    }
}
