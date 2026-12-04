//! Install the latest Xanadu release from GitHub, rebooting into it when nothing is playing.
//!
//! Settings come from /data/update.conf, then /etc/xanadu/update.conf (the data partition
//! wins, so a device can be repointed without a rebuild):
//!     REPO=<owner>/<name>      GitHub repo whose releases to follow (empty: no updates)
//!     CHANNEL=stable           stable releases only, or "prerelease" to include tags
//!                              like v1.3.0-rc.1
//! If the newest release is a higher version than /etc/xanadu-release and carries a
//! .raucb bundle, the bundle is downloaded to RAM and installed into the inactive slot by
//! RAUC straight away (at idle CPU and I/O priority, so playback carries on), and the Pi
//! reboots into it with tryboot once nothing is playing. xanadu-health commits the new slot
//! or rolls back. An update left staged by a power cut is rebooted into on the next run.
//!
//! Progress goes to /run/xanadu/update.json ({"state", "version", "progress" 0-1}) for the
//! scope to draw on its idle tube.

use std::cmp::Ordering;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const IDLE_FOR: Duration = Duration::from_secs(5 * 60); // silence required before rebooting
const POLL: Duration = Duration::from_secs(30);
const TMP: &str = "/run/xanadu-update";
const STATUS: &str = "/run/xanadu/update.json";
const PENDING: &str = "/data/rauc/pending"; // written by the tryboot backend when a slot is staged
const TRIED: &str = "/data/rauc/tried"; // we have rebooted into it: xanadu-health judges the result
const CONF: [&str; 2] = ["/data/update.conf", "/etc/xanadu/update.conf"];

type Error = Box<dyn std::error::Error>;

/// First KEY=value found in the given files.
fn setting(key: &str, paths: &[&str]) -> Option<String> {
    paths.iter().filter_map(|p| std::fs::read_to_string(p).ok()).find_map(|text| {
        text.lines().find_map(|line| {
            let (k, v) = line.trim().split_once('=')?;
            (k == key && !v.is_empty()).then(|| v.to_string())
        })
    })
}

/// Semantic-version ordering: 1.10.0 > 1.9.2 > 1.9.2-rc.2 > 1.9.2-rc.1 > 0.0.0-dev.*
fn version_cmp(a: &str, b: &str) -> Ordering {
    fn key(v: &str) -> ([u64; 3], bool, Vec<(bool, u64, String)>) {
        let (core, pre) = v.trim_start_matches('v').split_once('-').unwrap_or((v.trim_start_matches('v'), ""));
        let mut nums = [0; 3];
        for (n, part) in nums.iter_mut().zip(core.split('.')) {
            *n = part.parse().unwrap_or(0);
        }
        let pre = pre
            .split('.')
            .filter(|p| !p.is_empty())
            .map(|p| match p.parse() {
                Ok(n) => (false, n, String::new()), // numeric identifiers sort before alphanumeric ones
                Err(_) => (true, 0, p.to_string()),
            })
            .collect::<Vec<_>>();
        (nums, pre.is_empty(), pre) // a release sorts after its prereleases
    }
    key(a).cmp(&key(b))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .user_agent("xanadu-update")
        .build()
        .into()
}

/// (version, bundle URL) of the newest release with a bundle.
fn newest_release(repo: &str, prereleases: bool) -> Result<Option<(String, String)>, Error> {
    let text = agent()
        .get(&format!("https://api.github.com/repos/{repo}/releases?per_page=30"))
        .header("Accept", "application/vnd.github+json")
        .call()?
        .body_mut()
        .read_to_string()?;
    let releases: Value = serde_json::from_str(&text)?;
    let mut best: Option<(String, String)> = None;
    for rel in releases.as_array().into_iter().flatten() {
        let flag = |k: &str| rel.get(k).and_then(Value::as_bool).unwrap_or(false);
        if flag("draft") || (flag("prerelease") && !prereleases) {
            continue;
        }
        let bundle = rel.get("assets").and_then(Value::as_array).into_iter().flatten().find(|a| {
            a.get("name").and_then(Value::as_str).is_some_and(|n| n.ends_with(".raucb"))
        });
        let (Some(bundle), Some(tag)) = (bundle, rel.get("tag_name").and_then(Value::as_str)) else { continue };
        let Some(url) = bundle.get("browser_download_url").and_then(Value::as_str) else { continue };
        let version = tag.trim_start_matches('v').to_string();
        if best.as_ref().is_none_or(|b| version_cmp(&version, &b.0) == Ordering::Greater) {
            best = Some((version, url.to_string()));
        }
    }
    Ok(best)
}

/// True if any audio stream is running (AirPlay or Bluetooth playback).
fn playing() -> bool {
    let out = Command::new("runuser")
        .args(["-u", "xanadu", "--", "env", "XDG_RUNTIME_DIR=/run/user/1000", "pactl", "-f", "json", "list", "sink-inputs"])
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let out = if out.trim().is_empty() { "[]" } else { out.as_str() };
    match serde_json::from_str::<Value>(out) {
        Ok(Value::Array(inputs)) => inputs.iter().any(|s| !s.get("corked").and_then(Value::as_bool).unwrap_or(true)),
        _ => true, // can't tell: assume busy
    }
}

fn report(state: &str, version: &str, progress: f64) {
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(Path::new(STATUS).parent().unwrap())?;
        let tmp = format!("{STATUS}.tmp");
        let progress = (progress * 1000.0).round() / 1000.0;
        std::fs::write(&tmp, json!({"state": state, "version": version, "progress": progress}).to_string())?;
        std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
        std::fs::rename(&tmp, STATUS)
    };
    if let Err(e) = write() {
        eprintln!("{STATUS}: {e}");
    }
}

fn clear_report() {
    let _ = std::fs::remove_file(STATUS);
}

/// Download to path, reporting 0-50% of the update's progress.
fn download(url: &str, path: &str, version: &str) -> Result<(), Error> {
    let mut resp = agent().get(url).call()?;
    let total: u64 = resp.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(0);
    let mut body = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(path)?;
    let (mut got, mut last) = (0u64, u64::MAX);
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        got += n as u64;
        let pct = if total > 0 { (got * 100 / total).min(100) } else { 0 };
        if pct != last {
            last = pct;
            report("downloading", version, pct as f64 / 200.0);
        }
    }
    if total > 0 && got != total {
        return Err(format!("download ended at {got} of {total} bytes").into());
    }
    file.sync_all()?;
    Ok(())
}

/// rauc install, mapping its percentages onto 50-100% of the update's progress.
fn install(path: &str, version: &str) -> Result<(), Error> {
    let mut child = Command::new("sh")
        .args(["-c", "exec rauc install \"$1\" 2>&1", "sh", path])
        .stdout(Stdio::piped())
        .spawn()?;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line?;
        println!("{line}");
        let digits: String = line.trim_start().chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() && line.trim_start()[digits.len()..].starts_with('%') {
            report("installing", version, 0.5 + digits.parse::<f64>().unwrap_or(0.0) / 200.0);
        }
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(format!("rauc install failed ({status})").into());
    }
    Ok(())
}

fn wait_idle() {
    let mut quiet_since: Option<Instant> = None;
    loop {
        if playing() {
            quiet_since = None;
        } else if let Some(t) = quiet_since {
            if t.elapsed() >= IDLE_FOR {
                return;
            }
        } else {
            quiet_since = Some(Instant::now());
        }
        std::thread::sleep(POLL);
    }
}

fn reboot_when_idle() -> Result<(), Error> {
    wait_idle();
    println!("rebooting into the new version (trial boot)");
    std::fs::File::create(TRIED)?;
    let _ = Command::new("sync").status();
    let status = Command::new("systemctl").args(["reboot", "--reboot-argument=0 tryboot"]).status()?;
    if !status.success() {
        return Err(format!("systemctl reboot failed ({status})").into());
    }
    Ok(())
}

fn update() -> Result<(), Error> {
    let Some(repo) = setting("REPO", &CONF) else {
        println!("no REPO configured; updates disabled");
        return Ok(());
    };
    if !Command::new("rauc").args(["status", "--output-format=json"]).stdout(Stdio::null()).stderr(Stdio::null()).status()?.success() {
        return Err("rauc is not ready".into());
    }
    if Path::new(PENDING).exists() {
        println!("an update is staged; rebooting into it once idle");
        report("installed", "", 1.0);
        return reboot_when_idle();
    }

    let have = setting("VERSION", &["/etc/xanadu-release"]).unwrap_or_else(|| "0".into());
    let prereleases = setting("CHANNEL", &CONF).as_deref() == Some("prerelease");
    let Some((want, url)) = newest_release(&repo, prereleases)?.filter(|(v, _)| version_cmp(v, &have) == Ordering::Greater) else {
        println!("up to date ({have})");
        return Ok(());
    };
    println!("update available: {have} -> {want}");

    std::fs::create_dir_all(TMP)?;
    if !Command::new("mount").args(["-t", "tmpfs", "-o", "size=2g", "tmpfs", TMP]).status()?.success() {
        return Err(format!("could not mount a tmpfs on {TMP}").into());
    }
    let bundle = format!("{TMP}/update.raucb");
    println!("downloading {url}");
    let result = download(&url, &bundle, &want).and_then(|_| install(&bundle, &want));
    let _ = Command::new("umount").args(["--lazy", TMP]).status(); // rauc may still hold the bundle open
    if let Err(e) = result {
        clear_report();
        return Err(e);
    }
    report("installed", &want, 1.0);
    reboot_when_idle()
}

fn main() -> ExitCode {
    match update() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::version_cmp;
    use std::cmp::Ordering::*;

    #[test]
    fn semver_order() {
        assert_eq!(version_cmp("1.10.0", "1.9.2"), Greater);
        assert_eq!(version_cmp("1.9.2", "1.9.2-rc.2"), Greater);
        assert_eq!(version_cmp("1.9.2-rc.2", "1.9.2-rc.1"), Greater);
        assert_eq!(version_cmp("1.9.2-rc.10", "1.9.2-rc.9"), Greater);
        assert_eq!(version_cmp("0.0.1", "0.0.0-dev.202612040000"), Greater);
        assert_eq!(version_cmp("v0.1.8", "0.1.8"), Equal);
        assert_eq!(version_cmp("0.1.8", "0"), Greater);
    }
}
