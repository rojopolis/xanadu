//! The knob below the centre scope (a Grayhill optical encoder with a push switch).
//!
//! A Pico 2 reads it and appears over USB as a HID dial with a button (prototype/knob-fw):
//! one input device with REL_DIAL, a step per detent, and BTN_0. (Wired to the Pi's GPIOs
//! through the kernel's rotary-encoder and gpio-key overlays it would instead be REL_X and
//! KEY_ENTER on two devices, given with --encoder and --button; both work.) This turns
//! those into:
//!
//!     turn               volume of the playing source (the phone's own slider moves)
//!     click              play / pause
//!     double click       next track
//!     triple click       previous track
//!     press and hold     open the settings menu on the centre scope
//!
//! While the menu is open (the scope says so over its socket), turns move around the menu,
//! a click selects and a hold goes back. The same routing drives the scope's easter-egg
//! game: turn moves the paddle, click serves, hold quits. Volume only changes while a
//! source is connected, as with the Stream Deck, so the Pi's own output stays at 0 dB.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Parser;

use xanadu_controls::sources::{describe, Command, Sources};

const CLICK_GAP: Duration = Duration::from_millis(350); // after a click, wait this long for another
const HOLD_HINT: Duration = Duration::from_millis(300); // held this long, the scope starts drawing the hold
                                                        // ring (release after this, before HOLD, is an
                                                        // abandoned hold, not a click)
const HOLD: Duration = Duration::from_millis(700); // held this long opens the menu (or goes back in it)
const VOLUME_EVERY: Duration = Duration::from_millis(80); // between volume requests while turning
const RETRY: Duration = Duration::from_secs(2); // between attempts to find the devices or the scope

const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const TURN: [u16; 2] = [0x07, 0x00]; // REL_DIAL (the Pico), REL_X (the GPIO overlay)
const PRESS: [u16; 2] = [0x100, 28]; // BTN_0 (the Pico), KEY_ENTER (the GPIO overlay)

// The Pico knob: its USB IDs (pid.codes test IDs) and product name (the kernel prefixes the
// maker). Other devices, like HDMI-CEC or the DAC's HID controls, also report keys and axes.
const KNOB_ID: (&str, &str, &str) = ("0003", "1209", "0001"); // bus (USB), vendor, product
const KNOB_NAME: &str = "Xanadu Knob";

#[derive(Parser)]
#[command(about = "The Xanadu knob: volume, playback and the scope's settings menu")]
struct Args {
    /// The scope's control socket [default: $XDG_RUNTIME_DIR/xanadu-scope.sock]
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Encoder input device (default: the Pico knob, found by its USB IDs)
    #[arg(long)]
    encoder: Option<PathBuf>,
    /// Button input device (default: the encoder's)
    #[arg(long)]
    button: Option<PathBuf>,
    /// Log media actions instead of performing them
    #[arg(long)]
    dry_run: bool,
    /// Log what goes to and from the scope
    #[arg(short, long)]
    verbose: bool,
}

struct Input {
    path: PathBuf,
    file: File,
}

impl Input {
    fn open(path: &Path) -> std::io::Result<Input> {
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
        Ok(Input { path: path.to_owned(), file })
    }

    fn name(&self) -> String {
        let event = self.path.file_name().unwrap_or_default().to_string_lossy();
        read_sys(&format!("/sys/class/input/{event}/device/name"))
    }

    /// The events waiting, as (type, code, value).
    fn read(&mut self) -> std::io::Result<Vec<(u16, u16, i32)>> {
        const SIZE: usize = std::mem::size_of::<libc::input_event>();
        let mut events = Vec::new();
        let mut buf = [0u8; SIZE * 64];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    for ev in buf[..n].chunks_exact(SIZE) {
                        let at = SIZE - 8; // after the timestamp: u16 type, u16 code, i32 value
                        let ty = u16::from_ne_bytes([ev[at], ev[at + 1]]);
                        let code = u16::from_ne_bytes([ev[at + 2], ev[at + 3]]);
                        let value = i32::from_ne_bytes([ev[at + 4], ev[at + 5], ev[at + 6], ev[at + 7]]);
                        events.push((ty, code, value));
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(events),
                Err(e) => return Err(e),
            }
        }
    }
}

fn read_sys(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default().trim().to_string()
}

/// (encoder, button): the given devices, or the Pico knob (one device for both).
fn find_devices(args: &Args) -> Option<(Input, Option<Input>)> {
    if let Some(enc) = &args.encoder {
        let encoder = Input::open(enc).ok()?;
        let button = match &args.button {
            Some(b) => Some(Input::open(b).ok()?),
            None => None,
        };
        return Some((encoder, button));
    }
    for entry in std::fs::read_dir("/sys/class/input").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("event") {
            continue;
        }
        let dev = format!("/sys/class/input/{name}/device");
        let id = |f: &str| read_sys(&format!("{dev}/id/{f}"));
        if (id("bustype").as_str(), id("vendor").as_str(), id("product").as_str()) == KNOB_ID
            && read_sys(&format!("{dev}/name")).contains(KNOB_NAME)
        {
            return Input::open(&Path::new("/dev/input").join(&name)).ok().map(|i| (i, None));
        }
    }
    None
}

/// The scope's control socket: menu commands out, "menu open"/"menu closed" back.
struct Scope {
    path: PathBuf,
    verbose: bool,
    sock: Option<UnixStream>,
    tried: Option<Instant>,
    buf: Vec<u8>,
    menu_open: bool,
}

impl Scope {
    fn connect(&mut self) {
        if self.sock.is_some() || self.tried.is_some_and(|t| t.elapsed() < RETRY) {
            return;
        }
        self.tried = Some(Instant::now());
        if let Ok(s) = UnixStream::connect(&self.path) {
            if s.set_nonblocking(true).is_ok() {
                self.sock = Some(s);
                println!("connected to the scope");
            }
        }
    }

    fn send(&mut self, msg: &str) {
        if self.verbose {
            println!("scope <- {msg}");
        }
        self.connect();
        let Some(sock) = &mut self.sock else { return };
        // A line is far smaller than the socket buffer, so a non-blocking write takes it whole.
        if sock.write_all(format!("{msg}\n").as_bytes()).is_err() {
            self.drop_connection();
        }
    }

    fn receive(&mut self) {
        let Some(sock) = &mut self.sock else { return };
        let mut data = [0u8; 1024];
        match sock.read(&mut data) {
            Ok(0) => return self.drop_connection(),
            Ok(n) => self.buf.extend_from_slice(&data[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(_) => return self.drop_connection(),
        }
        while let Some(end) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line).trim().to_string();
            if self.verbose {
                println!("scope -> {line}");
            }
            // the menu and the easter-egg game both take the knob over
            match line.as_str() {
                "menu open" | "game on" => self.menu_open = true,
                "menu closed" | "game off" => self.menu_open = false,
                _ => {}
            }
        }
    }

    fn drop_connection(&mut self) {
        self.sock = None;
        self.menu_open = false;
    }
}

/// Playback actions on whichever source is active (or just logged, with --dry-run).
struct Media {
    sources: Option<Sources>,
}

impl Media {
    fn command(&mut self, cmd: Command) {
        let Some(sources) = &mut self.sources else {
            println!("media: {cmd:?}");
            return;
        };
        sources.pick();
        if let Err(e) = sources.command(cmd) {
            println!("{cmd:?}: {}", describe(&e)); // e.g. no AirPlay client connected
        }
    }

    /// Change the volume by `steps` detents; returns the new volume (0-100) or None.
    fn volume(&mut self, steps: i32) -> Option<u8> {
        let Some(sources) = &mut self.sources else {
            println!("media: volume {steps:+}");
            return None;
        };
        let live = sources.pick().is_some_and(|s| s.status != "stopped");
        if !live {
            return None; // no source: leave the Pi's output alone
        }
        let result = (0..steps.unsigned_abs()).try_for_each(|_| sources.change_volume(steps > 0)).and_then(|_| sources.volume());
        result.map_err(|e| println!("volume: {}", describe(&e))).ok().flatten()
    }
}

fn main() {
    let args = Args::parse();
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = args.socket.clone().unwrap_or_else(|| Path::new(&runtime).join("xanadu-scope.sock"));
    let mut scope = Scope { path, verbose: args.verbose, sock: None, tried: None, buf: Vec::new(), menu_open: false };
    let mut media = Media { sources: (!args.dry_run).then(Sources::connect) };
    let (mut encoder, mut button) = loop {
        if let Some(found) = find_devices(&args) {
            break found;
        }
        std::thread::sleep(RETRY);
    };
    match &button {
        None => println!("knob: {} ({})", encoder.path.display(), encoder.name()),
        Some(b) => println!("knob: {} ({}), {} ({})", encoder.path.display(), encoder.name(), b.path.display(), b.name()),
    }

    let mut pressed: Option<Instant> = None; // when the button went down
    let (mut hinted, mut held, mut spoiled) = (false, false, false);
    let (mut clicks, mut click_due) = (0u32, Instant::now());
    let (mut volume_steps, mut volume_due) = (0i32, Instant::now());
    loop {
        scope.connect();
        let now = Instant::now();
        // Wake for the next timer: hold thresholds, end of a click run, volume batch.
        let mut due = now + Duration::from_secs(1);
        if let Some(p) = pressed.filter(|_| !held && !spoiled) {
            due = due.min(p + if hinted { HOLD } else { HOLD_HINT });
        }
        if clicks > 0 {
            due = due.min(click_due);
        }
        if volume_steps != 0 {
            due = due.min(volume_due);
        }
        let mut fds = vec![libc::pollfd { fd: encoder.file.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        if let Some(b) = &button {
            fds.push(libc::pollfd { fd: b.file.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        let sock_fd = scope.sock.as_ref().map(|s| s.as_raw_fd());
        if let Some(fd) = sock_fd {
            fds.push(libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        }
        let timeout = due.saturating_duration_since(now).as_millis() as i32 + 1;
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) } < 0
            && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted
        {
            return;
        }
        let now = Instant::now();
        let ready = |i: usize| fds.get(i).is_some_and(|f| f.revents != 0);

        if sock_fd.is_some() && ready(fds.len() - 1) {
            scope.receive();
        }

        let mut events = Vec::new();
        for (i, dev) in std::iter::once(&mut encoder).chain(button.as_mut()).enumerate() {
            if ready(i) {
                match dev.read() {
                    Ok(evs) => events.extend(evs),
                    Err(e) => {
                        // the device went away: let systemd restart us
                        println!("{}: {e}", dev.path.display());
                        return;
                    }
                }
            }
        }

        let mut turned = 0;
        for (ty, code, value) in events {
            if ty == EV_REL && TURN.contains(&code) {
                turned += value;
            } else if ty == EV_KEY && PRESS.contains(&code) {
                if value == 1 {
                    // down
                    pressed = Some(now);
                    (hinted, held, spoiled) = (false, false, false);
                } else if value == 0 && pressed.is_some() {
                    // up
                    if hinted && !held {
                        scope.send("cancel");
                    }
                    if !held && !spoiled && !hinted {
                        if scope.menu_open {
                            scope.send("click");
                        } else {
                            clicks += 1;
                            click_due = now + CLICK_GAP;
                        }
                    }
                    pressed = None;
                }
            }
        }

        if turned != 0 {
            if pressed.is_some() && !held {
                // turning while pressed: neither a click nor a hold
                if hinted {
                    scope.send("cancel");
                }
                spoiled = true;
            }
            if scope.menu_open {
                scope.send(&format!("turn {turned}"));
            } else {
                if volume_steps == 0 {
                    volume_due = volume_due.max(now); // at most one request per VOLUME_EVERY
                }
                volume_steps += turned;
            }
        }

        if let Some(p) = pressed.filter(|_| !held && !spoiled) {
            if !hinted && now - p >= HOLD_HINT && !scope.menu_open {
                scope.send("holding");
                hinted = true;
            }
            if now - p >= HOLD {
                held = true;
                clicks = 0;
                let msg = if scope.menu_open { "back" } else { "menu" };
                scope.send(msg);
            }
        }

        if clicks > 0 && pressed.is_none() && now >= click_due {
            media.command(match clicks {
                1 => Command::PlayPause,
                2 => Command::Next,
                _ => Command::Previous,
            });
            clicks = 0;
        }

        if volume_steps != 0 && now >= volume_due {
            let level = media.volume(volume_steps);
            (volume_steps, volume_due) = (0, now + VOLUME_EVERY);
            if let Some(level) = level {
                scope.send(&format!("volume {level}"));
            }
        }
    }
}
