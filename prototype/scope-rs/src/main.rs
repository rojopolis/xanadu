//! Two-channel oscilloscope visualizer for Xanadu.
//!
//! Captures whatever the default PipeWire sink is playing (via its monitor source) and
//! draws one phosphor-style scope trace per channel. Between them a third tube acts as a
//! vector display: the current AirPlay album art (from shairport-sync's metadata pipe)
//! appears as a picture, then the beam traces its contour lines over it while the picture
//! fades, leaving only the vector drawing. During an OTA update the idle tube shows its
//! progress.

mod audio;
mod card;
mod display;
mod gfx;
mod meta;
mod text;
mod trace;

use std::sync::Arc;
use std::time::{Instant, SystemTime};

use clap::Parser;
use image::{Rgba, RgbaImage};

use audio::{triggered_window, Capture, Demo, Source, CHANNELS};
use card::{build_card, idle_path, update_logo, update_path, Card, Fonts};
use gfx::{Rect, Renderer, Settings, WINDOW};
use trace::Path;

const READY_FLAG: &str = "/tmp/xanadu-scope-ready"; // tells the boot splash the scope owns the display

#[derive(Parser)]
#[command(about = "Phosphor oscilloscope and vector-display visualizer for Xanadu")]
struct Args {
    /// PulseAudio/PipeWire source to capture (default: monitor of the default sink)
    #[arg(long, default_value = "@DEFAULT_MONITOR@")]
    device: String,
    /// vertical gain (1.0 = full scale fills panel)
    #[arg(long, default_value_t = 2.0)]
    gain: f32,
    /// phosphor decay time constant in ms
    #[arg(long, default_value_t = 70.0)]
    persistence: f32,
    /// beam brightness of a flat trace
    #[arg(long, default_value_t = 4.0)]
    intensity: f32,
    /// beam spot radius (Gaussian sigma) in px
    #[arg(long, default_value_t = 1.3)]
    beam: f32,
    /// CRT faceplate bulge
    #[arg(long, default_value_t = 0.035)]
    curvature: f32,
    /// ms for the vector display to redraw the whole picture
    #[arg(long, default_value_t = 120.0)]
    vector_refresh: f32,
    /// vector display phosphor decay time constant in ms
    #[arg(long, default_value_t = 450.0)]
    vector_persistence: f32,
    /// vector stroke brightness
    #[arg(long, default_value_t = 2.0)]
    vector_intensity: f32,
    /// vector beam spot radius in px
    #[arg(long, default_value_t = 0.8)]
    vector_beam: f32,
    /// vector tube bloom strength
    #[arg(long, default_value_t = 0.6)]
    vector_glow: f32,
    /// phosphor colour as hex RGB (P31 green)
    #[arg(long, default_value = "40ff70")]
    color: String,
    /// shairport-sync metadata pipe (for album art)
    #[arg(long, default_value = "/tmp/xanadu-metadata")]
    metadata: String,
    /// draw a synthetic signal instead of capturing
    #[arg(long)]
    demo: bool,
    /// show this image as the album art (testing)
    #[arg(long)]
    art: Option<String>,
    /// with --art, the track title to show (testing)
    #[arg(long)]
    title: Option<String>,
    /// with --art, replay the cover sequence every N s
    #[arg(long)]
    art_every: Option<f64>,
    /// save a PNG after --frames frames and exit
    #[arg(long)]
    screenshot: Option<String>,
    #[arg(long, default_value_t = 120)]
    frames: u64,
    /// print frame rate and CPU time every 5 s
    #[arg(long)]
    stats: bool,
    /// OTA progress file to show on the idle tube (also used to render the boot splash)
    #[arg(long, default_value = "/run/xanadu/update.json")]
    update_status: String,
}

/// Static layer: graticule in the red channel, labels in green (sampled through the warp).
fn build_overlay(w: u32, h: u32, panels: &[Rect; 2], font: &text::Font) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]));
    let put = |img: &mut RgbaImage, x: i64, y: i64, v: u8| {
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            img.get_pixel_mut(x as u32, y as u32)[0] = v;
        }
    };
    for (p, label) in panels.iter().zip(["L", "R"]) {
        let (x0, y0, pw, ph) = (p[0] as i64, p[1] as i64, p[2] as i64, p[3] as i64);
        for i in 1..10 {
            let x = x0 + pw * i / 10;
            for y in y0..=y0 + ph {
                put(&mut img, x, y, if i == 5 { 255 } else { 150 });
            }
        }
        for i in 1..8 {
            let y = y0 + ph * i / 8;
            for x in x0..=x0 + pw {
                put(&mut img, x, y, if i == 4 { 255 } else { 150 });
            }
        }
        let (cx, cy) = (x0 + pw / 2, y0 + ph / 2);
        for i in (1..50).filter(|i| i % 5 != 0) {
            // minor ticks on the centre axes, 5 per division
            let x = x0 + pw * i / 50;
            for y in cy - 4..=cy + 4 {
                put(&mut img, x, y, 220);
            }
        }
        for i in (1..40).filter(|i| i % 5 != 0) {
            let y = y0 + ph * i / 40;
            for x in cx - 4..=cx + 4 {
                put(&mut img, x, y, 220);
            }
        }
        let text = font.render(label, [0, 255, 0], None);
        for (tx, ty, px) in text.enumerate_pixels() {
            let (x, y) = (x0 + 24 + tx as i64, y0 + 18 + ty as i64);
            if x < w as i64 && y < h as i64 {
                let g = &mut img.get_pixel_mut(x as u32, y as u32)[1];
                *g = (*g as u32).max(px[3] as u32) as u8;
            }
        }
    }
    img
}

fn read_status(path: &str) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn cpu_time() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}

fn run(args: Args) -> Result<(), String> {
    let hex = |i: usize| u8::from_str_radix(args.color.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255) as f32 / 255.0;
    let settings = Settings {
        gain: args.gain,
        persistence: args.persistence,
        intensity: args.intensity,
        beam: args.beam,
        curvature: args.curvature,
        vector_refresh: args.vector_refresh,
        vector_persistence: args.vector_persistence,
        vector_intensity: args.vector_intensity,
        vector_beam: args.vector_beam,
        vector_glow: args.vector_glow,
        tint: [hex(0), hex(2), hex(4)],
    };

    let mut display = display::Display::open()?;
    std::fs::write(READY_FLAG, "").ok();
    let (w, h) = (display.width, display.height);
    let fonts = Arc::new(Fonts::load()?);

    // Layout: [ L scope ][ vector display (square) ][ R scope ]
    let pad = 16.0;
    let art_size = h as f32 - pad * 2.0;
    let panel_w = ((w as f32 - art_size - pad * 4.0) / 2.0).floor();
    let panels: [Rect; 2] = [[pad, pad, panel_w, art_size], [pad * 3.0 + panel_w + art_size, pad, panel_w, art_size]];
    let vec_rect: Rect = [pad * 2.0 + panel_w, pad, art_size, art_size];
    let vec_box = (art_size * 0.86).floor(); // keep the picture clear of the curved edges

    let overlay = build_overlay(w, h, &panels, &fonts.label);
    let mut renderer =
        Renderer::new(display.gl(), settings, (w, h), panels, vec_rect, vec_box, &overlay)?;

    let idle = idle_path(&fonts, vec_box);
    let logo = update_logo(&fonts, vec_box);
    let meta = meta::Metadata::start(args.metadata.clone(), "/tmp/xanadu-metadata.json".into(), fonts.clone(), vec_box as u32);

    let t0 = Instant::now();
    let clock = || t0.elapsed().as_secs_f64();
    let mut update: Option<serde_json::Value> = None;
    let (mut update_mtime, mut update_checked) = (None, -1.0);
    let mut showing_art = false;
    let idle_or_update = |update: &Option<serde_json::Value>| -> Option<Path> {
        match update {
            Some(u) => update_path(&logo, u, &fonts.title, vec_box),
            None => None,
        }
    };

    let test_card: Option<Card> = match &args.art {
        Some(path) => {
            let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            let img = meta::prepare(&data).ok_or(format!("{path}: not an image"))?;
            Some(build_card(Some(&img), args.title.as_deref(), vec_box as u32, &fonts.title))
        }
        None => None,
    };
    match &test_card {
        Some(c) => {
            renderer.set_art(Some(c), idle.as_ref(), clock());
            showing_art = true;
        }
        None => renderer.set_art(None, idle.as_ref(), clock()),
    }

    let mut source: Box<dyn Source> = if args.demo {
        Box::new(Demo::new())
    } else {
        Box::new(Capture::start(&args.device).map_err(|e| format!("parec: {e}"))?)
    };

    let mut art_version = 0;
    let (mut frames, mut last) = (0u64, clock());
    let (mut stat_t, mut stat_n, mut stat_cpu) = (clock(), 0u32, 0.0);
    loop {
        let now = clock();
        let dt = (now - last).min(0.1) as f32;
        last = now;
        let cpu0 = cpu_time();

        if let (Some(c), Some(every)) = (&test_card, args.art_every) {
            if now - renderer.art_shown >= every {
                renderer.set_art(Some(c), idle.as_ref(), now);
            }
        }
        if test_card.is_none() {
            let (card, version) = meta.latest();
            if version != art_version {
                art_version = version;
                showing_art = card.is_some();
                let fallback = idle_or_update(&update);
                renderer.set_art(card.as_deref(), fallback.as_ref().or(idle.as_ref()), now);
            }
        }

        if now - update_checked >= 0.5 {
            // OTA progress, shown on the idle tube
            update_checked = now;
            let m = mtime(&args.update_status);
            if m != update_mtime {
                update_mtime = m;
                update = m.and_then(|_| read_status(&args.update_status));
                if !showing_art {
                    let p = idle_or_update(&update);
                    renderer.set_path(p.as_ref().or(idle.as_ref()), false);
                }
            }
        }

        let samples = source.latest(WINDOW * 3);
        let windows = [triggered_window(&samples, 0, WINDOW), triggered_window(&samples, 1, WINDOW)];
        debug_assert_eq!(windows.len(), CHANNELS);
        renderer.frame(&windows, dt, now);
        frames += 1;

        if let Some(path) = &args.screenshot {
            if frames >= args.frames {
                renderer.screenshot().save(path).map_err(|e| format!("{path}: {e}"))?;
                return Ok(());
            }
        }

        display.present()?; // waits for vsync

        stat_cpu += cpu_time() - cpu0;
        stat_n += 1;
        if args.stats && now - stat_t >= 5.0 {
            println!("{:.1} fps, {:.1} ms CPU/frame", stat_n as f64 / (now - stat_t), stat_cpu / stat_n as f64 * 1000.0);
            (stat_t, stat_n, stat_cpu) = (now, 0, 0.0);
        }
    }
}

fn main() {
    if let Err(e) = run(Args::parse()) {
        eprintln!("xanadu-scope: {e}");
        std::process::exit(1);
    }
}
