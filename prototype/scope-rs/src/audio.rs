//! Signal sources: the default sink's monitor (through parec), or a synthetic test signal.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const RATE: usize = 48000;
pub const CHANNELS: usize = 2;
const RING: usize = RATE; // 1 s per channel
const BLOCK: usize = 512; // frames read from parec per chunk

pub trait Source {
    /// The last `n` stereo frames, oldest first, as [left, right] pairs.
    fn latest(&mut self, n: usize) -> Vec<[f32; 2]>;
}

struct Ring {
    frames: Vec<[f32; 2]>,
    pos: usize,
}

/// Reads float32 stereo frames from a PulseAudio/PipeWire source into a ring buffer.
pub struct Capture {
    ring: Arc<Mutex<Ring>>,
    child: Child,
}

impl Capture {
    pub fn start(device: &str) -> std::io::Result<Capture> {
        let mut child = Command::new("parec")
            .args(["-d", device, "--raw", "--format=float32le"])
            .arg(format!("--rate={RATE}"))
            .arg(format!("--channels={CHANNELS}"))
            .arg("--latency-msec=60")
            .stdout(Stdio::piped())
            .spawn()?;
        let ring = Arc::new(Mutex::new(Ring { frames: vec![[0.0; 2]; RING], pos: 0 }));
        let mut out = child.stdout.take().unwrap();
        let shared = ring.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; BLOCK * CHANNELS * 4];
            let mut have = 0;
            loop {
                match out.read(&mut buf[have..]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => have += n,
                }
                let whole = have / 8 * 8;
                let mut r = shared.lock().unwrap();
                for f in buf[..whole].chunks_exact(8) {
                    let l = f32::from_le_bytes(f[0..4].try_into().unwrap());
                    let rt = f32::from_le_bytes(f[4..8].try_into().unwrap());
                    let pos = r.pos;
                    r.frames[pos] = [l, rt];
                    r.pos = (pos + 1) % RING;
                }
                drop(r);
                buf.copy_within(whole..have, 0);
                have -= whole;
            }
        });
        Ok(Capture { ring, child })
    }
}

impl Source for Capture {
    fn latest(&mut self, n: usize) -> Vec<[f32; 2]> {
        let r = self.ring.lock().unwrap();
        (0..n).map(|i| r.frames[(r.pos + RING - n + i) % RING]).collect()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Synthetic stereo signal for testing the renderer without playing any audio.
pub struct Demo {
    start: Instant,
    seed: u64,
}

impl Demo {
    pub fn new() -> Demo {
        Demo { start: Instant::now(), seed: 0x9e3779b97f4a7c15 }
    }

    fn noise(&mut self) -> f64 {
        // xorshift; a sum of uniforms is plenty Gaussian for 0.2% of hiss
        let mut s = 0.0;
        for _ in 0..4 {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            s += (self.seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        }
        s * 0.002 * 1.732
    }
}

impl Source for Demo {
    fn latest(&mut self, n: usize) -> Vec<[f32; 2]> {
        use std::f64::consts::TAU;
        let t0 = self.start.elapsed().as_secs_f64();
        let wob = (t0 * 0.7).sin();
        let amp = 0.45 * (0.6 + 0.4 * (t0 * 2.1).sin());
        (0..n)
            .map(|i| {
                let t = t0 - (n - 1 - i) as f64 / RATE as f64;
                let left = 0.35 * (TAU * 220.0 * t).sin() + 0.18 * (TAU * 660.0 * t + 3.0 * wob).sin();
                let right = amp * (TAU * 110.0 * t).sin().signum() + 0.12 * (TAU * 1375.0 * t).sin();
                [(left + self.noise()) as f32, (right + self.noise()) as f32]
            })
            .collect()
    }
}

/// `window` samples of one channel starting at a rising zero crossing, so the trace holds still.
pub fn triggered_window(samples: &[[f32; 2]], ch: usize, window: usize) -> Vec<f32> {
    let search = samples.len() - window;
    let mut start = search;
    for i in (0..search.saturating_sub(1)).rev() {
        if samples[i][ch] < 0.0 && samples[i + 1][ch] >= 0.0 {
            start = i + 1;
            break;
        }
    }
    samples[start..start + window].iter().map(|f| f[ch]).collect()
}
