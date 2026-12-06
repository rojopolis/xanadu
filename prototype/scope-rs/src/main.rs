//! Two-channel oscilloscope visualizer for Xanadu.
//!
//! Captures whatever the default PipeWire sink is playing (via its monitor source) and
//! draws one phosphor-style scope trace per channel. Between them a third tube acts as a
//! vector display: the current AirPlay album art (from shairport-sync's metadata pipe)
//! appears as a picture, then the beam traces its contour lines over it while the picture
//! fades, leaving only the vector drawing. During an OTA update the idle tube shows its
//! progress, and while the Wi-Fi setup hotspot is open, how to join it.

mod audio;
mod card;
mod blackhole;
mod chaos;
mod clock;
mod control;
mod display;
mod game;
mod gfx;
mod idle;
mod mandala;
mod menu;
mod meta;
mod particles;
mod physics;
mod quantum;
mod scopes;
mod settings;
mod space;
mod text;
mod trace;
mod waves;
mod wifi;

use std::sync::Arc;
use std::time::{Instant, SystemTime};

use clap::Parser;
use serde_json::json;

use audio::{Capture, Demo, Source};
use card::{build_card, idle_path, update_logo, update_path, Card, Fonts};
use gfx::{Rect, Renderer, Settings};
use idle::{Effect, Idle, Timing};
use clock::Clock;
use control::{Cmd, Control};
use game::Game;
use mandala::Mandala;
use menu::{Action, Current, Setting, Style, Ui};
use settings::Prefs;
use scopes::{Mode, Scopes, HISTORY};
use trace::{ordered_path, Path};

const READY_FLAG: &str = "/tmp/xanadu-scope-ready"; // tells the boot splash the scope owns the display
const SILENCE: f32 = 3e-4; // peak below which the input counts as quiet (about -70 dBFS)

/// Set by SIGTERM/SIGINT: finish the frame (and its page flip), then exit cleanly.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_stop(_: libc::c_int) {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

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
    /// file holding the side tubes' mode (waveform, spectrum or xy); the Stream Deck
    /// writes it [default: ~/.local/state/xanadu/scope-mode]
    #[arg(long)]
    mode_file: Option<String>,
    /// start in this mode (waveform, spectrum or xy) until the mode file changes
    #[arg(long)]
    mode: Option<String>,
    /// burn-in saver: seconds of silence before the beams switch off and the picture goes
    #[arg(long, default_value_t = 60.0)]
    idle_after: f64,
    /// burn-in saver: seconds the vector tube stays dark before the picture comes back
    #[arg(long, default_value_t = 120.0)]
    idle_dark: f64,
    /// burn-in saver: seconds the picture shows before it goes again
    #[arg(long, default_value_t = 60.0)]
    idle_hold: f64,
    /// burn-in saver: always use this effect (dissolve, disintegrate, crt-off, explode, melt)
    /// instead of taking turns
    #[arg(long)]
    idle_effect: Option<String>,
    /// screen saver while the picture is gone: mandala, clock, a physics one (blackhole,
    /// threebody, rosette, galaxies, pulsar, lorenz, pendulum, chladni, fields, waves, bubble,
    /// cloud, orbitals, bohr), all (taking turns each dark spell), or none (dark)
    #[arg(long, default_value = "all")]
    screen_saver: String,
    /// clock screen saver: start each clock heading into a corner (to see it explode)
    #[arg(long)]
    clock_corner: bool,
    /// Unix socket for the knob service [default: $XDG_RUNTIME_DIR/xanadu-scope.sock]
    #[arg(long)]
    control_socket: Option<String>,
    /// settings chosen from the knob's menu [default: ~/.local/state/xanadu/settings.json]
    #[arg(long)]
    settings_file: Option<String>,
    /// start the easter-egg game straight away and keep it going regardless of the track (testing)
    #[arg(long)]
    game: bool,
    /// mandala screen saver: always draw this kind (0 Flower of Life, 1 Sri Yantra,
    /// 2 Metatron's Cube, 3 phyllotaxis, 4 Islamic rosette, 5 pentagrams) (testing)
    #[arg(long)]
    mandala_kind: Option<u32>,
}

fn read_status(path: &str) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn mtime(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The device's first IP address, if it has one.
fn ip_address() -> Option<String> {
    std::process::Command::new("hostname")
        .arg("-I")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next().map(str::to_string))
}

/// Lines for the menu's INFO page.
fn info_lines(update: &Option<serde_json::Value>) -> Vec<String> {
    let version = std::fs::read_to_string("/etc/xanadu-release")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("VERSION=").map(str::to_string)))
        .unwrap_or_else(|| "UNKNOWN".into());
    let ip = ip_address().unwrap_or_else(|| "NO NETWORK".into());
    let upd = match update {
        Some(u) => {
            let state = u.get("state").and_then(|s| s.as_str()).unwrap_or("updating").to_uppercase();
            let pct = (u.get("progress").and_then(|p| p.as_f64()).unwrap_or(0.0) * 100.0).round();
            format!("UPDATE {state} {pct}%")
        }
        None => "NO UPDATE RUNNING".into(),
    };
    vec![format!("VERSION {version}"), format!("IP {ip}"), upd]
}

fn write_atomic(path: &str, text: &str) {
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn cpu_time() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}

fn run(args: Args) -> Result<(), String> {
    let hex = |i: usize| u8::from_str_radix(args.color.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255) as f32 / 255.0;
    let settings = Settings {
        persistence: args.persistence,
        beam: args.beam,
        curvature: args.curvature,
        vector_refresh: args.vector_refresh,
        vector_persistence: args.vector_persistence,
        vector_intensity: args.vector_intensity,
        vector_beam: args.vector_beam,
        vector_glow: args.vector_glow,
        tint: [hex(0), hex(2), hex(4)],
    };

    unsafe {
        libc::signal(libc::SIGTERM, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_stop as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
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

    let overlays: Vec<_> = Mode::ALL.iter().map(|&m| scopes::overlay(m, w, h, &panels, &fonts.label, &fonts.small)).collect();
    let mut renderer = Renderer::new(display.gl(), settings, (w, h), panels, vec_rect, vec_box, &overlays)?;
    let mut scopes = Scopes::new(panels, args.gain, args.intensity);
    let mode_file = args.mode_file.clone().unwrap_or_else(|| {
        format!("{}/.local/state/xanadu/scope-mode", std::env::var("HOME").unwrap_or_default())
    });
    let read_mode = || std::fs::read_to_string(&mode_file).ok().and_then(|s| Mode::parse(&s));
    let mut mode = args.mode.as_deref().and_then(Mode::parse).or_else(read_mode).unwrap_or(Mode::Waveform);
    let (mut mode_mtime, mut mode_checked) = (mtime(&mode_file), -1.0);
    renderer.set_mode(mode.index());

    let idle = idle_path(&fonts, vec_box);
    let logo = update_logo(&fonts, vec_box);
    let meta = meta::Metadata::start(args.metadata.clone(), "/tmp/xanadu-metadata.json".into(), fonts.clone(), vec_box as u32);

    let t0 = Instant::now();
    let clock = || t0.elapsed().as_secs_f64();
    let mut update: Option<serde_json::Value> = None;
    let (mut update_mtime, mut update_checked) = (None, -1.0);
    let mut showing_art = false;
    let mut wifi_state: Option<serde_json::Value> = None;
    let (mut wifi_mtime, mut wifi_checked) = (None, -1.0);
    let mut setup: Option<Path> = None; // how to join the Wi-Fi setup hotspot, while it's open
    let wifi_client = wifi::Client::new();
    // What the tube shows with no cover: an update's progress, Wi-Fi setup, or the logo.
    let idle_or_update = |update: &Option<serde_json::Value>, setup: &Option<Path>| -> Option<Path> {
        match update {
            Some(u) => update_path(&logo, u, &fonts.title, vec_box),
            None => setup.clone(),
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

    let only = match args.idle_effect.as_deref() {
        Some(name) => Some(Effect::parse(name).ok_or(format!("unknown effect {name}"))?),
        None => None,
    };
    let timing = Timing { after: args.idle_after, dark: args.idle_dark, hold: args.idle_hold };
    let mut saver = Idle::new(timing, only, clock());
    if !["all", "mandala", "clock", "none"].contains(&args.screen_saver.as_str()) && !physics::names().any(|n| n == args.screen_saver) {
        return Err(format!("unknown screen saver {}", args.screen_saver));
    }

    // Settings from the knob's menu, over the command line's.
    let home = std::env::var("HOME").unwrap_or_default();
    let settings_file = args.settings_file.clone().unwrap_or_else(|| format!("{home}/.local/state/xanadu/settings.json"));
    let defaults = Prefs {
        saver: args.screen_saver.clone(), wait: Some(args.idle_after), colour: args.color.clone(), brightness: "medium".into(),
        menu: "rainbow".into(),
    };
    let mut prefs = Prefs::load(&settings_file, defaults);
    let mut savers = prefs.savers();
    renderer.set_tint(prefs.tint());
    renderer.set_brightness(prefs.brightness());
    scopes.set_intensity(args.intensity * prefs.brightness());
    saver.set_after(prefs.wait.unwrap_or(f64::INFINITY));

    let socket = args.control_socket.clone().unwrap_or_else(|| {
        format!("{}/xanadu-scope.sock", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into()))
    });
    let mut control = Control::bind(&socket).map_err(|e| eprintln!("xanadu-scope: {socket}: {e} (no knob)")).ok();
    let mut ui = Ui::new(fonts.clone(), Style::parse(&prefs.menu));
    let (mut info, mut network, mut info_at) = (Vec::new(), Vec::new(), -10.0);
    let mut overlay_was = false;
    let mut game: Option<Game> = None;
    let mut game_for: Option<String> = None; // the track it was started for (once per play)
    let mut last_sound = clock();
    let mut spell = 0usize; // dark spells so far, to take turns
    let mut mandala: Option<(u64, Mandala)> = None; // (which one, design)
    let mut clock_saver: Option<Clock> = None;
    let mut sim: Option<Box<dyn physics::Sim>> = None;
    let mut seed = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_secs());

    let mut art_version = 0;
    let (mut frames, mut last) = (0u64, clock());
    let (mut stat_t, mut stat_n, mut stat_cpu) = (clock(), 0u32, 0.0);
    while !STOP.load(std::sync::atomic::Ordering::Relaxed) {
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
                let fallback = idle_or_update(&update, &setup);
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
                    let p = idle_or_update(&update, &setup);
                    renderer.set_path(p.as_ref().or(idle.as_ref()), false);
                }
            }
        }

        if now - wifi_checked >= 0.5 {
            wifi_checked = now;
            let m = mtime(wifi::STATE);
            if m != wifi_mtime {
                wifi_mtime = m;
                wifi_state = m.and_then(|_| read_status(wifi::STATE));
                let was = setup.is_some();
                setup = wifi_state.as_ref().filter(|_| wifi::hotspot(&wifi_state)).and_then(|s| wifi::setup_path(s, &fonts.title, vec_box));
                if !showing_art && (was || setup.is_some()) {
                    let p = idle_or_update(&update, &setup);
                    renderer.set_path(p.as_ref().or(idle.as_ref()), false);
                }
                info_at = -10.0; // the NETWORK page follows straight away
            }
        }
        for found in wifi_client.poll() {
            ui.networks(found);
        }

        if now - mode_checked >= 0.1 {
            // the Stream Deck's mode key
            mode_checked = now;
            let m = mtime(&mode_file);
            if m != mode_mtime {
                mode_mtime = m;
                if let Some(new) = read_mode() {
                    mode = new;
                    renderer.set_mode(mode.index());
                }
            }
        }

        // The knob: menu commands, and settings applied as they're chosen.
        let mut replies: Vec<&str> = Vec::new();
        for cmd in control.as_mut().map_or(Vec::new(), |c| c.poll()) {
            if let Some(g) = game.as_mut() {
                // the knob plays the game: turn moves the paddle, click serves, hold quits
                match cmd {
                    Cmd::Turn(n) => g.turn(n),
                    Cmd::Click => g.click(),
                    Cmd::Back => game = None,
                    _ => {}
                }
                if game.is_none() {
                    replies.push("game off");
                }
                continue;
            }
            let (action, reply) = ui.command(cmd, now);
            replies.extend(reply);
            let Some(action) = action else { continue };
            let save = matches!(action, Action::Set(s, _) if s != Setting::Mode);
            match action {
                Action::Set(Setting::Mode, v) => {
                    if let Some(m) = Mode::parse(v) {
                        mode = m;
                        renderer.set_mode(mode.index());
                        write_atomic(&mode_file, &format!("{v}\n")); // the Stream Deck key follows
                    }
                }
                Action::Set(Setting::Saver, v) => {
                    prefs.saver = v.into();
                    savers = prefs.savers();
                }
                Action::Set(Setting::Wait, v) => {
                    prefs.wait = v.parse().ok();
                    saver.set_after(prefs.wait.unwrap_or(f64::INFINITY));
                }
                Action::Set(Setting::Colour, v) => {
                    prefs.colour = v.into();
                    renderer.set_tint(prefs.tint());
                }
                Action::Set(Setting::Brightness, v) => {
                    prefs.brightness = v.into();
                    renderer.set_brightness(prefs.brightness());
                    scopes.set_intensity(args.intensity * prefs.brightness());
                }
                Action::Set(Setting::MenuStyle, v) => {
                    prefs.menu = v.into();
                    ui.set_style(Style::parse(v));
                }
                Action::CheckUpdates => {
                    let _ = std::process::Command::new("sudo")
                        .args(["-n", "systemctl", "start", "--no-block", "xanadu-update.service"])
                        .spawn();
                }
                Action::WifiScan => wifi_client.send(json!({"cmd": "scan"})),
                Action::WifiJoin(ssid, psk) => wifi_client.send(json!({"cmd": "connect", "ssid": ssid, "psk": psk})),
                Action::WifiHotspot => wifi_client.send(json!({"cmd": "hotspot"})),
                Action::WifiForget => wifi_client.send(json!({"cmd": "forget"})),
            }
            if save {
                prefs.save(&settings_file);
            }
        }
        replies.extend(ui.tick(now));
        if let Some(c) = control.as_mut() {
            for r in replies {
                c.send(r);
            }
        }
        if ui.is_open() && now - info_at > 2.0 {
            (info, info_at) = (info_lines(&update), now);
            network = wifi::lines(&wifi_state, ip_address());
        }
        let mut overlay = ui.path(now, dt, &Current { mode, prefs: &prefs, info: &info, network: &network }, vec_box, art_size);

        let samples = source.latest(HISTORY);
        let peak = samples[samples.len() - 4096..].iter().flatten().fold(0f32, |m, s| m.max(s.abs()));

        // Easter egg: Breakout while a track with "breakout" in its title plays.
        if peak > SILENCE {
            last_sound = now;
        }
        let title = if test_card.is_some() { args.title.clone() } else { meta.title() };
        let egg = title.as_deref().is_some_and(game::wanted);
        if !egg {
            game_for = None;
        }
        let playing = now - last_sound < 2.0;
        let mut game_started = false;
        // The game comes in where the cover would be traced: after the cover has shown.
        if game.is_none() && ((egg && playing && game_for != title && renderer.tracing(now)) || (args.game && game_for.is_none())) {
            renderer.dismiss_art(now);
            game = Some(Game::new(fonts.clone(), vec_box, art_size, now));
            game_for = title.clone().or(Some(String::new()));
            game_started = true;
            ui.command(Cmd::Back, now); // close the menu if it was open
            if let Some(c) = control.as_mut() {
                c.send("menu closed");
                c.send("game on");
            }
        }
        if let Some(g) = game.as_mut() {
            let track_over = !args.game && (!egg || !playing);
            if track_over || !g.update(now, dt) {
                game = None;
                if let Some(c) = control.as_mut() {
                    c.send("game off");
                }
            } else {
                overlay = ordered_path(&g.strokes(now)).map(|p| (p, game_started));
            }
        }
        let (effect, progress) = saver.update(now, dt as f64, peak > SILENCE || update.is_some() || setup.is_some() || overlay.is_some());
        renderer.set_idle(effect, progress);
        let showing = mandala.is_some() || clock_saver.is_some() || sim.is_some();
        let mut saver_drew = true;
        match saver.dark_time().filter(|_| !savers.is_empty()) {
            Some(t) if savers[spell % savers.len()] == "clock" => {
                let mut restart = clock_saver.is_none();
                if restart {
                    seed += 1;
                    let mut c = Clock::new(fonts.clone(), seed.wrapping_mul(97), vec_box);
                    if args.clock_corner {
                        c.aim_at_corner(vec_box, art_size, 4.0);
                    }
                    clock_saver = Some(c);
                }
                let c = clock_saver.as_mut().unwrap();
                let path = c.path(dt, vec_box, art_size);
                restart |= c.take_reborn();
                if restart && args.clock_corner {
                    c.aim_at_corner(vec_box, art_size, 4.0);
                }
                match c.explosion() {
                    Some((p, centre)) => {
                        renderer.set_saver(path.as_ref(), restart, true, clock::SKETCH, Effect::Explode, p, Some(centre))
                    }
                    None => {
                        // Leave the way the logo went: dissolve over the last moments of the spell.
                        let fade = ((t - (saver.dark_length() - mandala::FADE)) / mandala::FADE).clamp(0.0, 1.0) as f32;
                        renderer.set_saver(path.as_ref(), restart, true, clock::SKETCH, Effect::Dissolve, fade, None);
                    }
                }
            }
            Some(t) if physics::names().any(|n| n == savers[spell % savers.len()]) => {
                let restart = sim.is_none();
                if restart {
                    seed += 1;
                    sim = physics::make(savers[spell % savers.len()], seed);
                }
                let path = sim.as_mut().and_then(|s| s.frame(t as f32, vec_box));
                let fade = ((t - (saver.dark_length() - mandala::FADE)) / mandala::FADE).clamp(0.0, 1.0) as f32;
                renderer.set_saver(path.as_ref(), restart, true, physics::SKETCH, Effect::Dissolve, fade, None);
            }
            Some(t) => {
                // A few mandalas per dark spell, each dissolving as its turn ends.
                let count = (saver.dark_length() / 40.0).round().max(1.0);
                let life = saver.dark_length() / count;
                let which = (t / life) as u64;
                let local = t - which as f64 * life;
                let restart = mandala.as_ref().is_none_or(|m| m.0 != which);
                if restart {
                    seed += 1;
                    mandala = Some((which, Mandala::new(seed, args.mandala_kind)));
                }
                let fade = ((local - (life - mandala::FADE)) / mandala::FADE).clamp(0.0, 1.0) as f32;
                let path = mandala.as_ref().unwrap().1.path(local as f32, vec_box);
                renderer.set_saver(path.as_ref(), restart, false, mandala::SKETCH, Effect::Dissolve, fade, None);
            }
            None if showing => {
                mandala = None;
                clock_saver = None;
                sim = None;
                spell += 1;
                renderer.set_saver(None, false, false, 0.0, Effect::Dissolve, 0.0, None);
            }
            None => saver_drew = false,
        }
        // The knob's overlays (menu, hold ring, volume) take the vector tube over.
        match &overlay {
            Some((path, restart)) => renderer.set_saver(Some(path), *restart, true, 0.0, Effect::Dissolve, 0.0, None),
            None if overlay_was && !saver_drew => renderer.set_saver(None, false, false, 0.0, Effect::Dissolve, 0.0, None),
            None => {}
        }
        overlay_was = overlay.is_some();
        let traces = (!saver.beams_off(now)).then(|| scopes.traces(mode, &samples, dt, renderer.keep(dt)));
        renderer.frame(traces.as_ref(), dt, now);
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
            println!(
                "{:.1} fps, {:.1} ms CPU/frame, peak {:.1} dBFS, saver {:?} {:.2}",
                stat_n as f64 / (now - stat_t), stat_cpu / stat_n as f64 * 1000.0, 20.0 * peak.max(1e-9).log10(), effect, progress
            );
            (stat_t, stat_n, stat_cpu) = (now, 0, 0.0);
        }
    }
    display.shutdown();
    Ok(())
}

fn main() {
    if let Err(e) = run(Args::parse()) {
        eprintln!("xanadu-scope: {e}");
        std::process::exit(1);
    }
}
