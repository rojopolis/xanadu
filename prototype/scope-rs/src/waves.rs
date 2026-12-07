//! The ripple screen saver. (Chladni figures are a scope mode, driven by the music: see
//! scopes.rs.)


use crate::physics::{circle, clipped_circle, lit_path, Lit, Sim};
use crate::trace::{Path, Pt};

// ------------------------------------------------------------------------------ ripples

const C: f32 = 0.3; // wave speed, unit coordinates per second
const EMIT: f32 = 0.45; // seconds between wavefronts

#[derive(Clone, Copy, PartialEq)]
enum Scene {
    Pair,     // two sources in phase: the fronts' crossings trace the interference pattern
    Sonic,    // a source speeding up through the speed of sound: Doppler, then a Mach cone
    Circling, // a source on a circle: the fronts bunch up ahead of it, a spiral
}

/// Circular wavefronts spreading from moving sources: an interfering pair, a source
/// accelerating through the sound barrier into a Mach cone, and one going round in a
/// circle. The fronts fade as they spread.
pub struct Ripples {
    scene: Scene,
    began: f32,
    next: f32,
    fronts: Vec<(f32, Pt)>, // when and where each was emitted
}

impl Ripples {
    pub fn new(seed: u64) -> Ripples {
        let scene = [Scene::Pair, Scene::Sonic, Scene::Circling][(seed % 3) as usize];
        Ripples { scene, began: 0.0, next: 0.0, fronts: Vec::new() }
    }

    fn length(&self) -> f32 {
        match self.scene {
            Scene::Sonic => 13.0,
            _ => 24.0,
        }
    }

    /// The sources' positions `tau` s into the scene.
    fn sources(&self, tau: f32) -> Vec<Pt> {
        match self.scene {
            Scene::Pair => vec![[-0.22, 0.0], [0.22, 0.0]],
            Scene::Sonic if tau < 9.3 => vec![[-1.3 + C * (0.5 * tau + 0.05 * tau * tau), 0.0]],
            Scene::Sonic => vec![],
            Scene::Circling => {
                let a = tau * 0.85 * C / 0.35;
                vec![[0.35 * a.cos(), 0.35 * a.sin()]]
            }
        }
    }
}

impl Sim for Ripples {
    fn frame(&mut self, t: f32, size: f32) -> Option<Path> {
        if t - self.began > self.length() {
            self.scene = match self.scene {
                Scene::Pair => Scene::Sonic,
                Scene::Sonic => Scene::Circling,
                Scene::Circling => Scene::Pair,
            };
            self.began = t;
            self.next = t;
        }
        while self.next <= t {
            for p in self.sources(self.next - self.began) {
                self.fronts.push((self.next, p));
            }
            self.next += EMIT;
        }
        self.fronts.retain(|(born, _)| (t - born) * C < 2.2);
        let mut out: Vec<Lit> = Vec::new();
        for (born, p) in &self.fronts {
            let age = t - born;
            let b = 1.1 * (-age / 5.0).exp();
            out.extend(clipped_circle(*p, (age * C).max(0.003), 1.0).into_iter().map(|s| (s, b)));
        }
        for p in self.sources(t - self.began) {
            out.push((circle(p, 0.02, 12), 2.2));
        }
        lit_path(&out, size)
    }
}
