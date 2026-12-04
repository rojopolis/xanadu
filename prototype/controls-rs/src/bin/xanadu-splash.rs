//! Boot splash: the scope's LOADING frame on the console framebuffer, with its progress
//! bar filling until the scope takes over the display.
//!
//! There is no real progress to report, so the bar is paced by how long the previous boot
//! took to bring the scope up (kept on the data partition), easing off near the end rather
//! than stopping if this boot is slower.
//!
//! The frames are converted to the framebuffer's format when the image is built:
//!     xanadu-splash --prepare <empty.png> <full.png> <dir>
//! writes the LOADING frame with an empty bar (splash.rgb565) and the region where the
//! full-bar frame clearly differs from it (splash-bar.rgb565, ignoring film grain, padded
//! for the bloom; its box in splash-bar.json), which the splash reveals left to right.

use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

const DIR: &str = "/opt/xanadu";
const READY: &str = "/tmp/xanadu-scope-ready"; // touched by the scope once it owns the display
const LAST: &str = "/data/xanadu/boot-seconds"; // how long the last boot took to get there
const FB: &str = "/sys/class/graphics/fb0";
const W: usize = 1920;
const H: usize = 515;
const DEFAULT_BOOT: f64 = 15.0;
const PAD: u32 = 12;

type Error = Box<dyn std::error::Error>;

fn boottime() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn last_boot() -> Option<f64> {
    read(LAST)?.parse::<f64>().ok().filter(|t| t.is_finite()).map(|t| t.clamp(5.0, 120.0))
}

fn progress(t: f64, expected: f64) -> f64 {
    if t < expected * 0.95 {
        return t / expected;
    }
    0.95 + 0.05 * (1.0 - 0.5f64.powf((t - expected * 0.95) / expected))
}

fn is_mount(path: &str) -> bool {
    match (std::fs::metadata(path), std::fs::metadata("/")) {
        (Ok(p), Ok(root)) => p.dev() != root.dev(),
        _ => false,
    }
}

fn show() -> Result<(), Error> {
    let fb_dev = Path::new("/dev/fb0");
    for _ in 0..50 {
        if unsafe { libc::access(c"/dev/fb0".as_ptr(), libc::W_OK) } == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if read(&format!("{FB}/virtual_size")).as_deref() != Some(&format!("{W},{H}")) || read(&format!("{FB}/bits_per_pixel")).as_deref() != Some("16") {
        return Ok(());
    }
    let frame = std::fs::read(format!("{DIR}/splash.rgb565"))?;
    let bar = std::fs::read(format!("{DIR}/splash-bar.rgb565"))?;
    let bx: Value = serde_json::from_str(&std::fs::read_to_string(format!("{DIR}/splash-bar.json"))?)?;
    let get = |k: &str| bx.get(k).and_then(Value::as_u64).map(|v| v as usize).ok_or("bad splash-bar.json");
    let (x0, y0, x1, y1) = (get("x0")?, get("y0")?, get("x1")?, get("y1")?);
    let bw = x1 - x0;

    let fb = std::fs::OpenOptions::new().write(true).open(fb_dev)?;
    fb.write_all_at(&frame, 0)?;

    let (mut expected, mut shown) = (last_boot(), 0usize);
    while !Path::new(READY).exists() {
        if expected.is_none() {
            expected = last_boot(); // /data is mounted partway through boot
        }
        let cols = (bw as f64 * progress(boottime(), expected.unwrap_or(DEFAULT_BOOT))).round() as usize;
        let cols = cols.min(bw);
        if cols > shown {
            for y in y0..y1 {
                let row = (y - y0) * bw * 2;
                fb.write_all_at(&bar[row + shown * 2..row + cols * 2], ((y * W + x0 + shown) * 2) as u64)?;
            }
            shown = cols;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(fb);

    if is_mount("/data") {
        let dir = Path::new(LAST).parent().unwrap();
        std::fs::create_dir_all(dir)?;
        std::fs::write(format!("{LAST}.tmp"), format!("{:.1}\n", boottime()))?;
        std::fs::rename(format!("{LAST}.tmp"), LAST)?;
    }
    Ok(())
}

/// Little-endian RGB565.
fn rgb565(img: &image::RgbImage) -> Vec<u8> {
    img.pixels()
        .flat_map(|p| {
            let [r, g, b] = p.0;
            (((r as u16 & 0xF8) << 8) | ((g as u16 & 0xFC) << 3) | (b as u16 >> 3)).to_le_bytes()
        })
        .collect()
}

fn prepare(empty: &str, full: &str, dir: &str) -> Result<(), Error> {
    let empty = image::open(empty)?.to_rgb8();
    let full = image::open(full)?.to_rgb8();
    if empty.dimensions() != full.dimensions() {
        return Err("the two frames differ in size".into());
    }
    // The bounding box of the pixels where the frames clearly differ.
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in full.enumerate_pixels() {
        let q = empty.get_pixel(x, y);
        if (0..3).any(|i| p[i].abs_diff(q[i]) > 24) {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x0 == u32::MAX {
        return Err("the frames are the same".into());
    }
    let (w, h) = full.dimensions();
    let (x0, y0, x1, y1) = (x0.saturating_sub(PAD), y0.saturating_sub(PAD), (x1 + PAD).min(w), (y1 + PAD).min(h));
    let bar = image::imageops::crop_imm(&full, x0, y0, x1 - x0, y1 - y0).to_image();
    std::fs::write(format!("{dir}/splash.rgb565"), rgb565(&empty))?;
    std::fs::write(format!("{dir}/splash-bar.rgb565"), rgb565(&bar))?;
    std::fs::write(format!("{dir}/splash-bar.json"), json!({"x0": x0, "y0": y0, "x1": x1, "y1": y1}).to_string())?;
    println!("splash bar region {x0},{y0} - {x1},{y1}");
    Ok(())
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [flag, empty, full, dir] if flag == "--prepare" => prepare(empty, full, dir),
        [] => show(),
        _ => Err("usage: xanadu-splash [--prepare <empty.png> <full.png> <dir>]".into()),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
