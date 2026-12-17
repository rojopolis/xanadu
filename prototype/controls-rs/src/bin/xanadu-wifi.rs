//! Wi-Fi setup for a device that has no network yet, and the backend of the scope's NETWORK
//! menu. Runs as root.
//!
//! If neither Ethernet nor a saved Wi-Fi network has connected 45 s after boot, it opens a
//! WPA2 hotspot "Xanadu-Setup-XXXX" (the end of wlan0's MAC address) with a password made up
//! each run; the scope shows both, with a QR code that joins it. Every name a phone looks up
//! on the hotspot resolves to the device (NetworkManager's dnsmasq, xanadu-captive.conf), so
//! its captive-portal check lands on the setup page served here, which lists the networks
//! around and takes a password. The hotspot closes when Ethernet comes up, and while it's
//! open it steps aside every few minutes to look for a saved network that may be back.
//!
//! A network that was working and drops gets a minute to come back before the hotspot opens,
//! and is rejoined with its saved password meanwhile: a mesh router that steers the Pi to a
//! node which then turns it away looks, to NetworkManager, like a missing password, and it
//! stops trying by itself.
//!
//! Status, for the scope: /run/xanadu-wifi/state.json
//!     {"state": "starting" | "online" | "offline" | "hotspot" | "connecting",
//!      "ethernet": bool, "wifi": the network joined, "ssid"/"password": the hotspot's,
//!      "joining": the network being joined, "error": why the last join failed}
//! Requests from the scope's menu, one JSON object per line on /run/xanadu-wifi/control.sock
//! (root:xanadu 0660), each answered with one line:
//!     {"cmd": "scan"}                              {"networks": [{"ssid", "signal", "secure"}]}
//!     {"cmd": "connect", "ssid", "psk", "hidden"}  {"ok": true}, progress in state.json
//!     {"cmd": "hotspot"}                           {"ok": true}: open it now, for a phone
//!     {"cmd": "forget"}                            {"ok": true}: delete the saved Wi-Fi networks

use std::ffi::CString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const IFACE: &str = "wlan0";
const HOTSPOT: &str = "xanadu-hotspot"; // its NetworkManager connection, kept in memory only
const ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 1);
const STATE: &str = "/run/xanadu-wifi/state.json";
const SOCKET: &str = "/run/xanadu-wifi/control.sock";
const BOOT_GRACE: Duration = Duration::from_secs(45); // for Ethernet or a saved network to connect
const LOST_GRACE: Duration = Duration::from_secs(60); // for a network that was working to come back, before the hotspot
const LOST_SETTLE: Duration = Duration::from_secs(10); // ...the first of it left to NetworkManager's own roaming
const RETRY: Duration = Duration::from_secs(180); // look for saved networks this often from the hotspot
const BUSY: Duration = Duration::from_secs(300); // ...unless someone used the setup page this recently
const MANUAL: Duration = Duration::from_secs(900); // a hotspot opened from the menu closes after this, unused
const REFUSED_RETRIES: usize = 3; // a join the router refuses is tried this many more times
const REFUSED: &str = "ROUTER REFUSED IT";
const PASSWORD_CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789"; // nothing to misread on the tube

#[derive(Clone)]
struct Net {
    ssid: String,
    signal: u32,
    secure: bool,
}

struct Hotspot {
    manual: bool,
    since: Instant,
}

#[derive(Default)]
struct State {
    hotspot: Option<Hotspot>,
    networks: Vec<Net>, // the last scan (none can be made while the hotspot is up)
    joining: Option<String>,
    error: Option<String>,
    portal_used: Option<Instant>,
    started: bool, // past the boot grace
    written: String,
}

struct Wifi {
    state: Mutex<State>,
    radio: Mutex<()>, // one change to wlan0 at a time; taken before `state`, never after
    ssid: String,
    password: String,
}

fn nmcli(args: &[&str]) -> Result<String, String> {
    let out = Command::new("nmcli").args(args).output().map_err(|e| format!("nmcli: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// The fields of a line of `nmcli -t` output (':' separated, with '\:' and '\\' escaped).
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.last_mut().unwrap().extend(chars.next()),
            ':' => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// Networks in range, strongest first, one entry per name.
fn scan() -> Vec<Net> {
    let text = nmcli(&["-t", "-f", "SSID,SIGNAL,SECURITY", "dev", "wifi", "list", "--rescan", "yes", "ifname", IFACE]).unwrap_or_default();
    let mut nets: Vec<Net> = Vec::new();
    for f in text.lines().map(fields) {
        if f.len() < 3 || f[0].is_empty() {
            continue;
        }
        let net = Net { ssid: f[0].clone(), signal: f[1].parse().unwrap_or(0), secure: !f[2].is_empty() && f[2] != "--" };
        match nets.iter_mut().find(|n| n.ssid == net.ssid) {
            Some(n) if net.signal > n.signal => *n = net,
            Some(_) => {}
            None => nets.push(net),
        }
    }
    nets.sort_by(|a, b| b.signal.cmp(&a.signal));
    nets.truncate(24);
    nets
}

/// Whether Ethernet is up, and the Wi-Fi network joined, if any.
fn links() -> (bool, Option<String>) {
    let (mut eth, mut wifi) = (false, None);
    for f in nmcli(&["-t", "-f", "TYPE,STATE,CONNECTION", "dev"]).unwrap_or_default().lines().map(fields) {
        if f.len() < 3 || f[1] != "connected" || f[2] == HOTSPOT {
            continue;
        }
        match f[0].as_str() {
            "ethernet" => eth = true,
            "wifi" => wifi = Some(f[2].clone()), // the connection's name: the SSID, as `dev wifi connect` names it
            _ => {}
        }
    }
    (eth, wifi)
}

fn online() -> bool {
    let (eth, wifi) = links();
    eth || wifi.is_some()
}

/// Whether NetworkManager is in the middle of joining a network itself.
fn connecting() -> bool {
    let text = nmcli(&["-t", "-f", "DEVICE,STATE", "dev"]).unwrap_or_default();
    text.lines().map(fields).any(|f| f.len() >= 2 && f[0] == IFACE && f[1].starts_with("connecting"))
}

/// Saved Wi-Fi connections: (name, UUID).
fn saved() -> Vec<(String, String)> {
    nmcli(&["-t", "-f", "NAME,UUID,TYPE", "con", "show"])
        .unwrap_or_default()
        .lines()
        .map(fields)
        .filter(|f| f.len() >= 3 && f[2] == "802-11-wireless" && f[0] != HOTSPOT)
        .map(|f| (f[0].clone(), f[1].clone()))
        .collect()
}

/// Bring up a saved network that's in range, with the password it was saved with, and name
/// it. NetworkManager won't by itself once a join has failed "for want of a password", which
/// is how a router's refusal or a failed roam ends. The caller holds the radio.
fn rejoin(nets: &[Net]) -> Option<String> {
    saved()
        .into_iter()
        .find(|(name, uuid)| nets.iter().any(|n| n.ssid == *name) && nmcli(&["--wait", "30", "con", "up", "uuid", uuid]).is_ok())
        .map(|(name, _)| name)
}

/// A saved network's profile, file and contents, to put back if joining it afresh fails.
fn keep(name: &str) -> Option<(String, Vec<u8>)> {
    let text = nmcli(&["-t", "-f", "NAME,TYPE,FILENAME", "con", "show"]).unwrap_or_default();
    let f = text.lines().map(fields).find(|f| f.len() >= 3 && f[0] == name && f[1] == "802-11-wireless")?;
    Some((f[2].clone(), std::fs::read(&f[2]).ok()?))
}

fn restore((path, profile): &(String, Vec<u8>)) {
    let written = std::fs::write(path, profile).and_then(|_| std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)));
    match written.map_err(|e| e.to_string()).and_then(|_| nmcli(&["con", "load", path])) {
        Ok(_) => eprintln!("xanadu-wifi: kept the saved network as it was"),
        Err(e) => eprintln!("xanadu-wifi: {path}: {e}"),
    }
}

fn forget(name: &str) {
    for (n, uuid) in saved() {
        if n == name {
            let _ = nmcli(&["con", "delete", "uuid", &uuid]);
        }
    }
}

impl Wifi {
    fn new() -> Wifi {
        let mac = std::fs::read_to_string(format!("/sys/class/net/{IFACE}/address")).unwrap_or_default();
        let tail: String = mac.trim().replace(':', "").chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
        let mut random = [0u8; 8];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let _ = f.read_exact(&mut random);
        }
        let password = random.iter().map(|b| PASSWORD_CHARS[*b as usize % PASSWORD_CHARS.len()] as char).collect();
        Wifi { state: Mutex::new(State::default()), radio: Mutex::new(()), ssid: format!("Xanadu-Setup-{}", tail.to_uppercase()), password }
    }

    fn hotspot_up(&self) -> bool {
        self.state.lock().unwrap().hotspot.is_some()
    }

    /// Open the hotspot (scanning first, while the radio is free). Takes the radio.
    fn open(&self, manual: bool) -> Result<(), String> {
        let _radio = self.radio.lock().unwrap();
        if self.hotspot_up() {
            return Ok(());
        }
        let nets = scan();
        if !nets.is_empty() {
            self.state.lock().unwrap().networks = nets;
        }
        let _ = nmcli(&["con", "delete", HOTSPOT]);
        nmcli(&[
            "con", "add", "save", "no", "type", "wifi", "ifname", IFACE, "con-name", HOTSPOT, "autoconnect", "no",
            "ssid", &self.ssid, "802-11-wireless.mode", "ap", "802-11-wireless.band", "bg",
            "ipv4.method", "shared", "ipv4.addresses", &format!("{ADDRESS}/24"), "ipv6.method", "disabled",
            "wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.psk", &self.password, "wifi-sec.proto", "rsn",
            "wifi-sec.pairwise", "ccmp", "wifi-sec.group", "ccmp", "wifi-sec.pmf", "disable",
        ])?;
        if let Err(e) = nmcli(&["--wait", "20", "con", "up", HOTSPOT]) {
            let _ = nmcli(&["con", "delete", HOTSPOT]);
            return Err(e);
        }
        eprintln!("xanadu-wifi: hotspot {} open", self.ssid);
        self.state.lock().unwrap().hotspot = Some(Hotspot { manual, since: Instant::now() });
        Ok(())
    }

    /// Close the hotspot. The caller holds the radio.
    fn close(&self) {
        let _ = nmcli(&["con", "delete", HOTSPOT]);
        self.state.lock().unwrap().hotspot = None;
        eprintln!("xanadu-wifi: hotspot closed");
    }

    fn join(&self, ssid: &str, psk: &str, hidden: bool) {
        {
            let mut s = self.state.lock().unwrap();
            s.joining = Some(ssid.to_string());
            s.error = None;
        }
        self.write();
        let radio = self.radio.lock().unwrap();
        let manual = self.state.lock().unwrap().hotspot.as_ref().map(|h| h.manual);
        let had_hotspot = manual.is_some();
        if had_hotspot {
            self.close();
            thread::sleep(Duration::from_secs(2));
        }
        let result = if !psk.is_empty() && !(8..=63).contains(&psk.len()) {
            Err("PASSWORD MUST BE 8-63 CHARACTERS".to_string())
        } else {
            let _ = nmcli(&["dev", "wifi", "rescan", "ifname", IFACE]);
            thread::sleep(Duration::from_secs(4));
            let kept = keep(ssid); // it worked once: a join that fails now needn't mean its password is wrong
            forget(ssid); // replaced, with the new password
            let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            connect(ssid, psk, hidden, since).map_err(|e| {
                eprintln!("xanadu-wifi: joining {ssid}: {e}");
                forget(ssid);
                if let Some(kept) = &kept {
                    restore(kept);
                }
                reason(&supplicant_log(since)).to_string()
            })
        };
        drop(radio);
        if result.is_ok() {
            eprintln!("xanadu-wifi: joined {ssid}");
        }
        {
            let mut s = self.state.lock().unwrap();
            s.joining = None;
            s.error = result.err().map(|why| format!("COULDN'T JOIN {ssid}: {why}"));
        }
        // straight back to the hotspot if the phone came from it or we're offline, to try again
        if self.state.lock().unwrap().error.is_some() && (had_hotspot || !online()) {
            if let Err(e) = self.open(manual.unwrap_or(false)) {
                eprintln!("xanadu-wifi: hotspot: {e}");
            }
        }
        self.write();
    }

    /// Write state.json if it changed.
    fn write(&self) {
        let (eth, wifi) = links();
        let mut s = self.state.lock().unwrap();
        let state = if s.joining.is_some() {
            "connecting"
        } else if s.hotspot.is_some() {
            "hotspot"
        } else if eth || wifi.is_some() {
            "online"
        } else if !s.started {
            "starting"
        } else {
            "offline"
        };
        let open = s.hotspot.is_some();
        let v = json!({
            "state": state, "ethernet": eth, "wifi": wifi, "joining": s.joining, "error": s.error,
            "ssid": open.then_some(&self.ssid), "password": open.then_some(&self.password),
        });
        let text = format!("{v}\n");
        if text != s.written {
            let tmp = format!("{STATE}.tmp");
            if std::fs::write(&tmp, &text).is_ok() && std::fs::rename(&tmp, STATE).is_ok() {
                s.written = text;
            }
        }
    }
}

/// A short reason a join failed, for the tube and the setup page.
/// Join a network. Mesh routers (an Orbi, here) sometimes turn the Pi away for half a minute
/// or so (association rejected, status 16), and NetworkManager gives up after two refusals
/// as though the password were missing; so while it's the router refusing, not the password
/// failing, try the profile again.
fn connect(ssid: &str, psk: &str, hidden: bool, since: u64) -> Result<String, String> {
    let mut args = vec!["--wait", "45", "dev", "wifi", "connect", ssid, "ifname", IFACE];
    if !psk.is_empty() {
        args.extend(["password", psk]);
    }
    if hidden {
        args.extend(["hidden", "yes"]);
    }
    let mut result = nmcli(&args);
    for _ in 0..REFUSED_RETRIES {
        if result.is_ok() || reason(&supplicant_log(since)) != REFUSED {
            break;
        }
        eprintln!("xanadu-wifi: {ssid} refused us; trying again");
        thread::sleep(Duration::from_secs(10));
        result = nmcli(&["--wait", "45", "con", "up", "id", ssid]);
    }
    result
}

/// What wpa_supplicant said since a join started. NetworkManager's own error says "secrets
/// were required" for a wrong password and a refused association alike.
fn supplicant_log(since: u64) -> String {
    Command::new("journalctl")
        .args(["-u", "wpa_supplicant", "-o", "cat", "--no-pager", "--since", &format!("@{since}")])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn reason(log: &str) -> &'static str {
    if log.contains("WRONG_KEY") || log.contains("4-Way Handshake failed") {
        "WRONG PASSWORD?"
    } else if log.contains("ASSOC-REJECT") || log.contains("AUTH-REJECT") {
        REFUSED
    } else if log.contains("Trying to associate") {
        "NO CONNECTION"
    } else {
        "NOT FOUND"
    }
}

// ------------------------------------------------------------------------- control socket

fn serve_control(w: Arc<Wifi>) {
    let _ = std::fs::remove_file(SOCKET);
    let listener = match UnixListener::bind(SOCKET) {
        Ok(l) => l,
        Err(e) => return eprintln!("xanadu-wifi: {SOCKET}: {e}"),
    };
    // the scope (user xanadu) may use it
    let _ = std::fs::set_permissions(SOCKET, std::fs::Permissions::from_mode(0o660));
    let name = CString::new("xanadu").unwrap();
    let group = unsafe { libc::getgrnam(name.as_ptr()) };
    if !group.is_null() {
        let path = CString::new(SOCKET).unwrap();
        unsafe { libc::chown(path.as_ptr(), 0, (*group).gr_gid) };
    }
    for stream in listener.incoming().flatten() {
        let w = w.clone();
        thread::spawn(move || control(w, stream));
    }
}

fn control(w: Arc<Wifi>, stream: UnixStream) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    let text = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let ok = json!({"ok": true});
    let reply = match req.get("cmd").and_then(Value::as_str) {
        Some("scan") => {
            let nets = if w.hotspot_up() {
                w.state.lock().unwrap().networks.clone()
            } else {
                let _radio = w.radio.lock().unwrap();
                let nets = scan();
                w.state.lock().unwrap().networks = nets.clone();
                nets
            };
            json!({"networks": nets.iter().map(|n| json!({"ssid": n.ssid, "signal": n.signal, "secure": n.secure})).collect::<Vec<_>>()})
        }
        Some("connect") if !text("ssid").is_empty() => {
            let (ssid, psk, hidden) = (text("ssid"), text("psk"), req.get("hidden").and_then(Value::as_bool).unwrap_or(false));
            thread::spawn(move || w.join(&ssid, &psk, hidden));
            ok
        }
        Some("hotspot") => {
            thread::spawn(move || {
                if let Err(e) = w.open(true) {
                    eprintln!("xanadu-wifi: hotspot: {e}");
                }
                w.write();
            });
            ok
        }
        Some("forget") => {
            let _radio = w.radio.lock().unwrap();
            for (name, _) in saved() {
                forget(&name);
            }
            ok
        }
        _ => json!({"error": "unknown request"}),
    };
    let _ = (&stream).write_all(format!("{reply}\n").as_bytes());
}

// ----------------------------------------------------------------------------- setup page

fn serve_portal(w: Arc<Wifi>) {
    let listener = loop {
        match TcpListener::bind("0.0.0.0:80") {
            Ok(l) => break l,
            Err(e) => {
                eprintln!("xanadu-wifi: port 80: {e}");
                thread::sleep(Duration::from_secs(10));
            }
        }
    };
    for stream in listener.incoming().flatten() {
        // only phones on the hotspot get the page, not the rest of the network
        if stream.local_addr().map(|a| a.ip()).ok() != Some(IpAddr::V4(ADDRESS)) {
            continue;
        }
        let w = w.clone();
        thread::spawn(move || {
            let _ = portal(&w, stream);
        });
    }
}

fn portal(w: &Arc<Wifi>, mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 2048]);
    let head_end = loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|x| x == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 16384 {
            return Ok(());
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut request = lines.next().unwrap_or("").split_whitespace();
    let (method, path) = (request.next().unwrap_or(""), request.next().unwrap_or("/"));
    let header = |name: &str| {
        lines.clone().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let host = header("host").unwrap_or_default();
    let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0).min(8192);
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    w.state.lock().unwrap().portal_used = Some(Instant::now());

    if host != ADDRESS.to_string() && host != format!("{ADDRESS}:80") {
        // any other site, such as the phone checking for a captive portal: to the setup page
        return respond(&mut stream, "302 Found", &[("Location", &format!("http://{ADDRESS}/"))], "");
    }
    let page = if method == "POST" && path == "/join" {
        let form = parse_form(&String::from_utf8_lossy(&body));
        let get = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let other = get("other").trim().to_string();
        let (ssid, hidden) = if other.is_empty() { (get("ssid"), false) } else { (other, true) };
        let psk = get("psk");
        let locked = !hidden && w.state.lock().unwrap().networks.iter().any(|n| n.ssid == ssid && n.secure);
        if ssid.is_empty() {
            setup_page(w, Some("Choose a network."))
        } else if locked && psk.is_empty() {
            setup_page(w, Some(&format!("Enter the password for {ssid}.")))
        } else if !psk.is_empty() && !(8..=63).contains(&psk.len()) {
            setup_page(w, Some("Wi-Fi passwords are 8 to 63 characters."))
        } else {
            let (w, ssid2) = (w.clone(), ssid.clone());
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(1500)); // let this page reach the phone first
                w.join(&ssid2, &psk, hidden);
            });
            joining_page(&ssid)
        }
    } else {
        setup_page(w, None)
    };
    respond(&mut stream, "200 OK", &[("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-store")], &page)
}

fn respond(s: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &str) -> std::io::Result<()> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        out += &format!("{k}: {v}\r\n");
    }
    out += "\r\n";
    out += body;
    s.write_all(out.as_bytes())
}

fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (url_decode(k), url_decode(v))
        })
        .collect()
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(c) => {
                        out.push(c);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

const HEAD: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>Xanadu Wi-Fi</title><style>
:root{color-scheme:dark}
body{margin:0;background:#050805;color:#c8f5d2;font:16px/1.45 -apple-system,system-ui,sans-serif}
main{max-width:30rem;margin:0 auto;padding:1.5rem 1rem 3rem}
h1{font:600 1.15rem ui-monospace,Menlo,monospace;letter-spacing:.35em;color:#40ff70;text-shadow:0 0 10px #40ff7080;margin:.5rem 0 1.25rem}
.err{border:1px solid #ff8060;color:#ffc0b0;padding:.75rem .9rem;border-radius:10px;margin-bottom:1rem}
fieldset{border:0;padding:0;margin:0 0 .5rem}
.net{display:flex;align-items:center;gap:.75rem;padding:.8rem .9rem;border:1px solid #1d3a24;border-radius:10px;margin-bottom:.5rem;background:#0a120c}
.net:has(input:checked){border-color:#40ff70}
.name{flex:1;overflow-wrap:anywhere}
.bars{font-family:ui-monospace,monospace;color:#40ff70}
input[type=text],input[type=password]{width:100%;box-sizing:border-box;margin-top:.35rem;padding:.8rem;font-size:1rem;border-radius:10px;border:1px solid #1d3a24;background:#0a120c;color:#eaffee}
button{width:100%;padding:.9rem;font-size:1rem;font-weight:600;border:0;border-radius:10px;background:#40ff70;color:#02140a;margin-top:1.25rem}
details{margin:.5rem 0 1rem;color:#8fc79d}
.show{display:block;margin-top:.5rem;color:#8fc79d}
</style></head><body><main><h1>XANADU</h1>
"#;

fn setup_page(w: &Wifi, note: Option<&str>) -> String {
    let (nets, error) = {
        let s = w.state.lock().unwrap();
        (s.networks.clone(), s.error.clone())
    };
    let mut page = HEAD.to_string();
    if let Some(e) = note.map(str::to_string).or(error) {
        page += &format!("<div class=\"err\">{}</div>\n", html(&e));
    }
    page += "<p>Choose the Wi-Fi network for Xanadu.</p>\n<form method=\"post\" action=\"/join\"><fieldset>\n";
    if nets.is_empty() {
        page += "<p>No networks found. Enter yours under Other network.</p>\n";
    }
    for (i, n) in nets.iter().enumerate() {
        let bars = match n.signal {
            75.. => "▂▄▆█",
            50.. => "▂▄▆",
            25.. => "▂▄",
            _ => "▂",
        };
        page += &format!(
            "<label class=\"net\"><input type=\"radio\" name=\"ssid\" value=\"{0}\"{1}><span class=\"name\">{0}</span>{2}<span class=\"bars\">{bars}</span></label>\n",
            html(&n.ssid),
            if i == 0 { " checked" } else { "" },
            if n.secure { "🔒" } else { "" },
        );
    }
    page += r#"</fieldset>
<details><summary>Other network</summary><input type="text" name="other" placeholder="Network name" autocapitalize="off" autocorrect="off" spellcheck="false"></details>
<label>Password<input type="password" name="psk" id="psk" autocapitalize="off" autocorrect="off" spellcheck="false"></label>
<label class="show"><input type="checkbox" onclick="psk.type=this.checked?'text':'password'"> Show password</label>
<button>Join</button></form></main></body></html>
"#;
    page
}

fn joining_page(ssid: &str) -> String {
    format!(
        "{HEAD}<p>Joining <b>{}</b>…</p>\n<p>This setup network will close and your phone will go back to its usual Wi-Fi.</p>\n\
         <p>Watch Xanadu's screen. If it can't join, the setup network comes back within two minutes with the reason: join it again to retry.</p>\n\
         </main></body></html>\n",
        html(ssid)
    )
}

// ---------------------------------------------------------------------------------- main

fn main() {
    let _ = std::fs::create_dir_all("/run/xanadu-wifi");
    let w = Arc::new(Wifi::new());
    w.write();
    {
        let w = w.clone();
        thread::spawn(move || serve_control(w));
    }
    {
        let w = w.clone();
        thread::spawn(move || serve_portal(w));
    }
    let boot = Instant::now();
    let mut last_retry = Instant::now();
    let mut was_up = false;
    let mut lost: Option<Instant> = None; // when a link that was working went away
    loop {
        thread::sleep(Duration::from_secs(2));
        let (eth, wifi) = links();
        let up = eth || wifi.is_some();
        if up {
            was_up = true;
            lost = None;
        } else if w.hotspot_up() {
            lost = None; // counted from when it closes
        } else if was_up && lost.is_none() {
            eprintln!("xanadu-wifi: lost the network");
            lost = Some(Instant::now());
        }
        let (started, hotspot, joining, busy) = {
            let mut s = w.state.lock().unwrap();
            if !s.started && (up || boot.elapsed() > BOOT_GRACE) {
                s.started = true;
            }
            (s.started, s.hotspot.as_ref().map(|h| (h.manual, h.since)), s.joining.is_some(), s.portal_used.is_some_and(|t| t.elapsed() < BUSY))
        };
        if !started || joining {
            w.write();
            continue;
        }
        match hotspot {
            None if !up => match lost.filter(|t| t.elapsed() < LOST_GRACE && !saved().is_empty()) {
                Some(t) => {
                    if t.elapsed() > LOST_SETTLE && !connecting() {
                        let _radio = w.radio.lock().unwrap();
                        if let Some(name) = rejoin(&scan()) {
                            eprintln!("xanadu-wifi: back on {name}");
                        }
                    }
                }
                None => {
                    if let Err(e) = w.open(false) {
                        eprintln!("xanadu-wifi: hotspot: {e}");
                    }
                    last_retry = Instant::now();
                }
            },
            Some((false, _)) if eth => {
                // Ethernet plugged in: no need for setup
                let _radio = w.radio.lock().unwrap();
                w.close();
            }
            Some((true, since)) if since.elapsed() > MANUAL && !busy => {
                let _radio = w.radio.lock().unwrap();
                w.close(); // NetworkManager goes back to the saved network, or we reopen
            }
            Some((false, _)) if last_retry.elapsed() > RETRY && !busy && !saved().is_empty() => {
                // step aside, and join a saved network if one is back in range
                last_retry = Instant::now();
                let radio = w.radio.lock().unwrap();
                w.close();
                thread::sleep(Duration::from_secs(2));
                let nets = scan();
                if let Some(name) = rejoin(&nets) {
                    eprintln!("xanadu-wifi: back on {name}");
                }
                if !nets.is_empty() {
                    w.state.lock().unwrap().networks = nets;
                }
                drop(radio);
                if !online() {
                    if let Err(e) = w.open(false) {
                        eprintln!("xanadu-wifi: hotspot: {e}");
                    }
                }
            }
            _ => {}
        }
        w.write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse_fields() {
        assert_eq!(fields(r"my\:net:80:WPA2"), ["my:net", "80", "WPA2"]);
        assert_eq!(fields(r"back\\slash::"), ["back\\slash", "", ""]);
    }

    #[test]
    fn forms() {
        let f = parse_form("ssid=My+Net%21&psk=p%40ss%26word&other=");
        assert_eq!(f, [("ssid".into(), "My Net!".into()), ("psk".into(), "p@ss&word".into()), ("other".into(), String::new())]);
        assert_eq!(url_decode("%e2%9c%93%"), "✓%");
    }

    #[test]
    fn reasons() {
        let refused = "wlan0: Trying to associate with 08:36:c9:e9:46:f6 (SSID='homer' freq=5240 MHz)\n\
                       wlan0: CTRL-EVENT-ASSOC-REJECT bssid=00:00:00:00:00:00 status_code=16";
        assert_eq!(reason(refused), REFUSED);
        let wrong = "wlan0: WPA: 4-Way Handshake failed - pre-shared key may be incorrect\n\
                     wlan0: CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid=\"homer\" auth_failures=1 duration=10 reason=WRONG_KEY";
        assert_eq!(reason(&format!("{refused}\n{wrong}")), "WRONG PASSWORD?");
        assert_eq!(reason(""), "NOT FOUND");
    }
}
