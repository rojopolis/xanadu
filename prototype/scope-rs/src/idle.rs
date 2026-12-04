//! Burn-in saver. A real tube left showing the same picture would burn it into the
//! phosphor, so after a quiet spell the scope traces switch off (the graticule stays: on
//! a real scope it's printed on the glass) and the vector picture is taken apart by one of
//! a few effects. A screen saver (see mandala.rs) draws while it's gone; then the picture
//! reassembles, shows for a while, and goes again with the next effect, until there's
//! sound again.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    Dissolve = 1,
    Disintegrate = 2,
    CrtOff = 3,
    Explode = 4,
    Melt = 5,
}

impl Effect {
    pub const ALL: [Effect; 5] = [Effect::Dissolve, Effect::Disintegrate, Effect::CrtOff, Effect::Explode, Effect::Melt];

    pub fn parse(s: &str) -> Option<Effect> {
        Some(match s {
            "dissolve" => Effect::Dissolve,
            "disintegrate" => Effect::Disintegrate,
            "crt-off" => Effect::CrtOff,
            "explode" => Effect::Explode,
            "melt" => Effect::Melt,
            _ => return None,
        })
    }

    /// Seconds to take the picture apart (and to put it back together).
    fn duration(self) -> f64 {
        match self {
            Effect::CrtOff => 1.2,
            Effect::Dissolve => 3.0,
            _ => 4.0,
        }
    }
}

pub struct Timing {
    pub after: f64, // seconds of quiet before the first effect
    pub dark: f64,  // seconds the tube stays dark
    pub hold: f64,  // seconds the picture shows between effects
}

const RECOVER: f64 = 0.8; // seconds to put the picture back when there's sound again

pub struct Idle {
    timing: Timing,
    effects: Vec<Effect>, // used in turn
    quiet_since: f64,
    effect: Effect,
    progress: f64, // 0: whole picture, 1: gone
    dark: Option<f64>, // seconds into the current dark spell (screen saver time)
}

impl Idle {
    pub fn new(timing: Timing, only: Option<Effect>, now: f64) -> Idle {
        let effects = only.map_or(Effect::ALL.to_vec(), |e| vec![e]);
        Idle { timing, effect: effects[0], effects, quiet_since: now, progress: 0.0, dark: None }
    }

    /// Advance to `now`; `active` is whether anything is playing (or being shown, like an
    /// update) right now. Returns (effect, progress) for the vector display.
    pub fn update(&mut self, now: f64, dt: f64, active: bool) -> (Effect, f32) {
        if active {
            self.quiet_since = now;
        }
        let since = now - self.quiet_since - self.timing.after;
        self.dark = None;
        if since < 0.0 {
            // Sound again (or not quiet long enough yet): reverse whatever is under way.
            self.progress = (self.progress - dt / RECOVER).max(0.0);
            return (self.effect, self.progress as f32);
        }
        let t = &self.timing;
        let d = |e: Effect| e.duration();
        // One cycle per effect: apart, dark, back together, hold.
        let period = |e: Effect| d(e) + t.dark + d(e) + t.hold;
        let mut c = since % self.effects.iter().map(|&e| period(e)).sum::<f64>();
        for &e in &self.effects {
            if c < period(e) {
                self.effect = e;
                self.progress = if c < d(e) {
                    c / d(e)
                } else if c < d(e) + t.dark {
                    self.dark = Some(c - d(e));
                    1.0
                } else if c < d(e) + t.dark + d(e) {
                    1.0 - (c - d(e) - t.dark) / d(e)
                } else {
                    0.0
                };
                return (self.effect, self.progress as f32);
            }
            c -= period(e);
        }
        (self.effect, self.progress as f32)
    }

    /// Seconds of quiet before the first effect (infinite: never).
    pub fn set_after(&mut self, after: f64) {
        self.timing.after = after;
    }

    /// Seconds into the current dark spell, while the picture is gone.
    pub fn dark_time(&self) -> Option<f64> {
        self.dark
    }

    pub fn dark_length(&self) -> f64 {
        self.timing.dark
    }

    /// Quiet long enough that the scope traces should be off.
    pub fn beams_off(&self, now: f64) -> bool {
        now - self.quiet_since >= self.timing.after
    }
}
