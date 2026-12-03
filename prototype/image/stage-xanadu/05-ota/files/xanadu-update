#!/usr/bin/env python3
"""Install the latest Xanadu release from GitHub, rebooting into it when nothing is playing.

Settings come from /data/update.conf, then /etc/xanadu/update.conf (the data partition
wins, so a device can be repointed without a rebuild):
    REPO=<owner>/<name>      GitHub repo whose releases to follow (empty: no updates)
    CHANNEL=stable           stable releases only, or "prerelease" to include tags
                             like v1.3.0-rc.1
If the newest release is a higher version than /etc/xanadu-release and carries a
.raucb bundle, the bundle is downloaded to RAM and installed into the inactive slot by
RAUC straight away (at idle CPU and I/O priority, so playback carries on), and the Pi
reboots into it with tryboot once nothing is playing. xanadu-health commits the new slot
or rolls back. An update left staged by a power cut is rebooted into on the next run.

Progress goes to /run/xanadu/update.json ({"state", "version", "progress" 0-1}) for the
scope to draw on its idle tube.
"""

import json
import os
import re
import subprocess
import sys
import time
import urllib.request

IDLE_FOR = 5 * 60          # seconds of silence required before rebooting
POLL = 30
TMP = "/run/xanadu-update"
STATUS = "/run/xanadu/update.json"
PENDING = "/data/rauc/pending"       # written by the tryboot backend when a slot is staged
TRIED = "/data/rauc/tried"           # we have rebooted into it: xanadu-health judges the result


def setting(key, *paths):
    """First KEY=value found in the given files."""
    for path in paths:
        try:
            for line in open(path):
                k, _, v = line.strip().partition("=")
                if k == key and v:
                    return v
        except OSError:
            pass
    return None


def version_key(v):
    """Semantic-version ordering: 1.10.0 > 1.9.2 > 1.9.2-rc.2 > 1.9.2-rc.1 > 0.0.0-dev.*"""
    core, _, pre = v.lstrip("v").partition("-")
    nums = tuple(int(n) if n.isdigit() else 0 for n in core.split("."))
    nums = (nums + (0, 0, 0))[:3]
    if not pre:
        return nums, 1, ()
    return nums, 0, tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split("."))


def newest_release(repo, prereleases):
    """(version, bundle URL) of the newest release with a bundle, or (None, None)."""
    req = urllib.request.Request(f"https://api.github.com/repos/{repo}/releases?per_page=30",
                                 headers={"Accept": "application/vnd.github+json",
                                          "User-Agent": "xanadu-update"})
    with urllib.request.urlopen(req, timeout=30) as r:
        releases = json.load(r)
    best = (None, None)
    for rel in releases:
        if rel.get("draft") or (rel.get("prerelease") and not prereleases):
            continue
        bundles = [a for a in rel.get("assets", []) if a["name"].endswith(".raucb")]
        version = rel["tag_name"].lstrip("v")
        if bundles and (best[0] is None or version_key(version) > version_key(best[0])):
            best = (version, bundles[0]["browser_download_url"])
    return best


def playing():
    """True if any audio stream is running (AirPlay or Bluetooth playback)."""
    out = subprocess.run(["runuser", "-u", "xanadu", "--", "env", "XDG_RUNTIME_DIR=/run/user/1000",
                          "pactl", "-f", "json", "list", "sink-inputs"],
                         capture_output=True, text=True).stdout
    try:
        return any(not s.get("corked", True) for s in json.loads(out or "[]"))
    except json.JSONDecodeError:
        return True        # can't tell: assume busy


def report(state, version, progress):
    os.makedirs(os.path.dirname(STATUS), mode=0o755, exist_ok=True)
    tmp = STATUS + ".tmp"
    with open(tmp, "w") as f:
        json.dump({"state": state, "version": version, "progress": round(progress, 3)}, f)
    os.chmod(tmp, 0o644)
    os.replace(tmp, STATUS)


def clear_report():
    try:
        os.remove(STATUS)
    except FileNotFoundError:
        pass


def download(url, path, version):
    """Download to path, reporting 0-50% of the update's progress."""
    last = -1
    def hook(blocks, block_size, total):
        nonlocal last
        pct = min(100, blocks * block_size * 100 // total) if total > 0 else 0
        if pct != last:
            last = pct
            report("downloading", version, pct / 200)
    urllib.request.urlretrieve(url, path, reporthook=hook)


def install(path, version):
    """rauc install, mapping its percentages onto 50-100% of the update's progress."""
    proc = subprocess.Popen(["rauc", "install", path], stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True)
    for line in proc.stdout:
        print(line, end="")
        m = re.match(r"\s*(\d+)%", line)
        if m:
            report("installing", version, 0.5 + int(m[1]) / 200)
    if proc.wait():
        raise subprocess.CalledProcessError(proc.returncode, "rauc install")


def wait_idle():
    quiet_since = None
    while True:
        if playing():
            quiet_since = None
        elif quiet_since is None:
            quiet_since = time.monotonic()
        elif time.monotonic() - quiet_since >= IDLE_FOR:
            return
        time.sleep(POLL)


def main():
    conf = ("/data/update.conf", "/etc/xanadu/update.conf")
    repo = setting("REPO", *conf)
    if not repo:
        print("no REPO configured; updates disabled")
        return 0
    if subprocess.run(["rauc", "status", "--output-format=json"], capture_output=True).returncode:
        print("rauc is not ready")
        return 1
    if os.path.exists(PENDING):
        print("an update is staged; rebooting into it once idle")
        report("installed", "", 1.0)
        return reboot_when_idle()

    have = setting("VERSION", "/etc/xanadu-release") or "0"
    want, url = newest_release(repo, setting("CHANNEL", *conf) == "prerelease")
    if not want or version_key(want) <= version_key(have):
        print(f"up to date ({have})")
        return 0
    print(f"update available: {have} -> {want}")

    os.makedirs(TMP, exist_ok=True)
    subprocess.run(["mount", "-t", "tmpfs", "-o", "size=2g", "tmpfs", TMP], check=True)
    try:
        bundle = os.path.join(TMP, "update.raucb")
        print(f"downloading {url}")
        download(url, bundle, want)
        install(bundle, want)
    except BaseException:
        clear_report()
        raise
    finally:
        subprocess.run(["umount", "--lazy", TMP])        # rauc may still hold the bundle open
    report("installed", want, 1.0)
    return reboot_when_idle()


def reboot_when_idle():
    wait_idle()
    print("rebooting into the new version (trial boot)")
    open(TRIED, "w").close()
    subprocess.run(["sync"])
    subprocess.run(["systemctl", "reboot", "--reboot-argument=0 tryboot"], check=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
