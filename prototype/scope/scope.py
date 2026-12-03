#!/usr/bin/env python3
"""Two-channel oscilloscope visualizer for the Xanadu prototype.

Captures whatever the default PipeWire sink is playing (via its monitor
source) and draws one phosphor-style scope trace per channel. Between them a
third tube acts as a vector display: the current AirPlay album art (from
shairport-sync's metadata pipe) appears as a picture, then the beam traces its
contour lines over it while the picture fades, leaving only the vector drawing.

Rendering runs on the GPU (OpenGL ES 3.1 via moderngl):
  1. phosphor: a half-float buffer that decays exponentially every frame;
  2. beam: each sample-to-sample segment is drawn as a Gaussian line integral,
     so a fast-moving beam deposits less light than a slow one, as on a real CRT;
  3. bloom: two blurred mip levels of the phosphor for the glow;
  4. composite: curved CRT glass, edge-lit graticule, vignette.
"""

import argparse
import base64
import ctypes
import io
import json
import math
import os
import re
import subprocess
import threading
import time

import cv2
import moderngl
import numpy as np
import pygame

RATE = 48000
CHANNELS = 2
WINDOW = 1024            # samples shown per trace (~21 ms at 48 kHz)
RING = RATE              # 1 s ring buffer per channel
BLOCK = 512              # frames read from parec per chunk
ART_MAX = 1024           # cover art is downscaled to fit this before tracing
VEC_POINTS = 24000       # most points in one vector-display frame
VEC_SPACING = 1.2        # px between beam points along a stroke (at least)
VEC_TEX_W = 2048         # points texture width
VEC_INTRO = 2.0          # seconds to trace a new picture the first time
UPDATE_STATUS = "/run/xanadu/update.json"   # written by the OTA updater (xanadu-update)
READY_FLAG = "/tmp/xanadu-scope-ready"       # tells the boot splash the scope owns the display
ART_IN = 0.4             # a new cover fades in over this long,
ART_HOLD = 3.0           # is shown alone until this point, then traced over and faded out
ART_OUT = 5.0
MARQUEE_PAUSE = 1.5      # a title too long to fit waits this long after the cover appears,
MARQUEE_SPEED = 60       # then scrolls at this many px/s,
MARQUEE_HEIGHT = 0.7     # at this fraction of the title strip's height,
MARQUEE_PERSIST = 25     # with a short phosphor decay (ms) so moving type doesn't smear
MARQUEE_EDGE = 24        # px of soft fade at each end of the strip

BG = (2, 8, 4)


class Capture(threading.Thread):
    """Reads float32 stereo frames from the default sink's monitor into a ring buffer."""

    def __init__(self, device):
        super().__init__(daemon=True)
        self.ring = np.zeros((RING, CHANNELS), dtype=np.float32)
        self.pos = 0
        self.lock = threading.Lock()
        self.proc = subprocess.Popen(
            ["parec", "-d", device, "--raw", "--format=float32le",
             f"--rate={RATE}", f"--channels={CHANNELS}", "--latency-msec=60"],
            stdout=subprocess.PIPE,
        )

    def run(self):
        nbytes = BLOCK * CHANNELS * 4
        while True:
            buf = self.proc.stdout.read(nbytes)
            if not buf:
                break
            frames = np.frombuffer(buf, dtype=np.float32).reshape(-1, CHANNELS)
            n = len(frames)
            with self.lock:
                end = self.pos + n
                if end <= RING:
                    self.ring[self.pos:end] = frames
                else:
                    split = RING - self.pos
                    self.ring[self.pos:] = frames[:split]
                    self.ring[:n - split] = frames[split:]
                self.pos = end % RING

    def latest(self, n):
        with self.lock:
            idx = (np.arange(self.pos - n, self.pos)) % RING
            return self.ring[idx].copy()

    def stop(self):
        self.proc.terminate()


class DemoSignal:
    """Synthetic stereo signal for testing the renderer without playing any audio."""

    def latest(self, n):
        t0 = time.monotonic()
        t = t0 - np.arange(n)[::-1] / RATE
        wob = math.sin(t0 * 0.7)
        left = 0.35 * np.sin(2 * np.pi * 220 * t) + 0.18 * np.sin(2 * np.pi * 660 * t + 3 * wob)
        right = (0.45 * (0.6 + 0.4 * math.sin(t0 * 2.1)) * np.sign(np.sin(2 * np.pi * 110 * t))
                 + 0.12 * np.sin(2 * np.pi * 1375 * t))
        noise = np.random.default_rng().normal(0, 0.002, (n, 2))
        return (np.stack([left, right], axis=1) + noise).astype(np.float32)

    def stop(self):
        pass


ITEM_RE = re.compile(
    rb"<item><type>([0-9a-f]{8})</type><code>([0-9a-f]{8})</code><length>(\d+)</length>"
    rb"(?:\s*<data encoding=\"base64\">\s*(.*?)</data>)?\s*</item>", re.S)


class Metadata(threading.Thread):
    """Follows shairport-sync's metadata pipe and keeps the latest cover art, traced for the beam."""

    def __init__(self, path, dump_path, build):
        super().__init__(daemon=True)
        self.path = path
        self.dump_path = dump_path
        self.build = build       # (cover surface or None, title or None) -> (card, path)
        self.lock = threading.Lock()
        self.pict = None         # current cover (RGBA surface) and title, as received
        self.title = None
        self.shown = None        # (title, cover bytes hash) of the last card built
        self.timer = None
        self.art = None          # build_card() result, or None
        self.version = 0         # bumped whenever art changes
        self.items = {}          # "type/code" -> decoded value, for debugging

    @staticmethod
    def _decode(data):
        if not data:
            return None
        try:
            text = data.decode("utf-8")
            if text.isprintable():
                return text
        except UnicodeDecodeError:
            pass
        if len(data) in (1, 2, 4, 8):
            return int.from_bytes(data, "big")
        return f"<{len(data)} bytes>"

    def _dump(self, type_, code, data):
        key = f"{type_.decode(errors='replace')}/{code.decode(errors='replace')}"
        self.items[key] = {"value": self._decode(data), "at": time.strftime("%H:%M:%S")}
        tmp = self.dump_path + ".tmp"
        with open(tmp, "w") as f:
            json.dump(dict(sorted(self.items.items())), f, indent=2)
        os.replace(tmp, self.dump_path)

    def _set_art(self, art):
        with self.lock:
            self.art = art
            self.version += 1

    def _changed(self):
        """Title and cover arrive as separate items; build once both have settled."""
        if self.timer:
            self.timer.cancel()
        self.timer = threading.Timer(0.3, self._build)
        self.timer.daemon = True
        self.timer.start()

    def _build(self):
        pict, title = self.pict, self.title
        key = (title, hash(pygame.image.tobytes(pict, "RGBA")) if pict else None)
        if key == self.shown:              # resent unchanged, e.g. on pause/resume
            return
        self.shown = key
        self._set_art(self.build(pict, title) if pict or title else None)

    @staticmethod
    def _prepare(img):
        """Normalise to a 32-bit RGBA surface no larger than ART_MAX (no display needed)."""
        rgba = pygame.Surface(img.get_size(), pygame.SRCALPHA, 32)
        rgba.blit(img, (0, 0))
        w, h = rgba.get_size()
        if max(w, h) > ART_MAX:
            scale = ART_MAX / max(w, h)
            rgba = pygame.transform.smoothscale(rgba, (max(1, int(w * scale)), max(1, int(h * scale))))
        return rgba

    def _on_item(self, type_, code, data):
        self._dump(type_, code, data)
        if type_ == b"ssnc" and code == b"PICT":
            try:
                self.pict = self._prepare(pygame.image.load(io.BytesIO(data))) if data else None
            except pygame.error:
                self.pict = None
            self._changed()
        elif type_ == b"core" and code == b"minm":   # track title
            self.title = data.decode("utf-8", "replace").strip() or None
            self._changed()
        elif type_ == b"ssnc" and code == b"pend":   # playback session ended
            self.pict = self.title = None
            self._changed()

    def run(self):
        while True:
            if not os.path.exists(self.path):
                time.sleep(1)
                continue
            buf = b""
            with open(self.path, "rb") as pipe:      # blocks until shairport-sync opens it
                for chunk in iter(lambda: pipe.read1(65536), b""):
                    buf += chunk
                    last = 0
                    for m in ITEM_RE.finditer(buf):
                        type_, code = bytes.fromhex(m[1].decode()), bytes.fromhex(m[2].decode())
                        data = base64.b64decode(m[4]) if m[4] else b""
                        self._on_item(type_, code, data)
                        last = m.end()
                    buf = buf[last:]

    def latest(self):
        with self.lock:
            return self.art, self.version


def triggered_window(samples):
    """Return WINDOW samples starting at a rising zero crossing so the trace holds still."""
    search = samples[:len(samples) - WINDOW]
    crossings = np.where((search[:-1] < 0) & (search[1:] >= 0))[0]
    start = crossings[-1] + 1 if len(crossings) else len(samples) - WINDOW
    return samples[start:start + WINDOW]


def _split_at_border(c, w, h):
    """Drop contour points on the image edge, so region outlines don't trace the frame."""
    on = (c[:, 0] <= 0) | (c[:, 0] >= w - 1) | (c[:, 1] <= 0) | (c[:, 1] >= h - 1)
    if not on.any():
        return [np.vstack([c, c[:1]])]                   # closed outline
    runs, cur = [], []
    for p, edge in zip(c, on):
        if edge:
            if len(cur) > 1:
                runs.append(np.array(cur))
            cur = []
        else:
            cur.append(p)
    if len(cur) > 1:
        runs.append(np.array(cur))
    return runs


def _resample(p, spacing):
    cum = np.concatenate([[0.0], np.cumsum(np.linalg.norm(np.diff(p, axis=0), axis=1))])
    t = np.append(np.arange(0.0, cum[-1], spacing), cum[-1])
    return np.stack([np.interp(t, cum, p[:, 0]), np.interp(t, cum, p[:, 1])], axis=1)


def trace(surf, bw, bh, levels=4, work_px=320, thresholds=None):
    """Outline an image as strokes, fitted and centred in a bw x bh box (px).

    Outlines the regions above a few luminance quantiles (a contour map of the
    picture), or above fixed `thresholds` (crisp for text).
    """
    w, h = surf.get_size()
    work = min(1.0, work_px / max(w, h))
    sw, sh = max(1, round(w * work)), max(1, round(h * work))
    rgb = np.ascontiguousarray(pygame.surfarray.array3d(surf).swapaxes(0, 1))
    gray = cv2.cvtColor(cv2.resize(rgb, (sw, sh), interpolation=cv2.INTER_AREA), cv2.COLOR_RGB2GRAY)
    if thresholds is None:
        gray = cv2.GaussianBlur(gray, (5, 5), 0)
        thresholds = np.unique(np.percentile(gray, np.linspace(0, 100, levels + 2)[1:-1]).round())

    strokes = []
    for t in thresholds:
        _, mask = cv2.threshold(gray, t, 255, cv2.THRESH_BINARY)
        contours, _ = cv2.findContours(mask, cv2.RETR_LIST, cv2.CHAIN_APPROX_NONE)
        for c in contours:
            for run in _split_at_border(c.reshape(-1, 2), sw, sh):
                run = cv2.approxPolyDP(run.astype(np.float32).reshape(-1, 1, 2), 0.7, False).reshape(-1, 2)
                if len(run) > 1 and cv2.arcLength(run.reshape(-1, 1, 2), False) >= 16 * work * 320 / work_px:
                    strokes.append(run)
    scale = min(bw / sw, bh / sh)
    offset = np.array([bw - sw * scale, bh - sh * scale]) / 2
    return [(s + 0.5) * scale + offset for s in strokes]


def beam_path(strokes, priority=()):
    """Join strokes into one looping beam path of evenly spaced points.

    Keeps all `priority` strokes plus the longest others that fit the point
    budget, orders them nearest-first, and resamples them. Returns (points,
    spacing), float32 (N, 2), or None if there is nothing to draw. The beam is
    never blanked; moves between strokes are long, fast segments that come out
    faint, as on a real vector display.
    """
    length = lambda st: np.linalg.norm(np.diff(st, axis=0), axis=1).sum()
    keep = list(priority)
    total = sum(map(length, keep))
    lengths = [length(st) for st in strokes]
    for i in np.argsort(lengths)[::-1]:                  # longest first, within budget
        if total + lengths[i] > VEC_POINTS * VEC_SPACING:
            break
        keep.append(strokes[i])
        total += lengths[i]
    if not keep:
        return None
    spacing = max(VEC_SPACING, total / VEC_POINTS)

    path, pos = [], np.array([0.0, 0.0])
    while keep:
        starts = np.array([st[0] for st in keep])
        ends = np.array([st[-1] for st in keep])
        ds, de = np.linalg.norm(starts - pos, axis=1), np.linalg.norm(ends - pos, axis=1)
        i = int(np.argmin(np.minimum(ds, de)))
        st = keep.pop(i)
        if de[i] < ds[i]:
            st = st[::-1]
        pts = _resample(st, spacing)
        path += [pts[:1], pts]                           # dwell a moment where the beam lands
        pos = st[-1]
    return np.concatenate(path).astype(np.float32), spacing


def render_text(text, font, color, bg=None):
    surf = font.render(text, True, color, bg)
    return Metadata._prepare(surf) if bg is not None else surf


def title_fits(title, font, box_w, box_h):
    """Whether the title fits the strip at >= 45% of full height (otherwise it scrolls)."""
    return font.size(title)[0] <= box_w * font.get_height() / box_h / 0.45


def build_marquee(title, font, width, strip):
    """A scrolling title: one loop of text plus a gap, as a bitmap and as a beam path.

    Returns (surface, path, loop_w); both are in display px, with the text starting at x = 0.
    """
    text = render_text(title, font, (235, 240, 236))
    w, h = text.get_size()
    scale = strip * MARQUEE_HEIGHT / h
    tw, th = round(w * scale), round(h * scale)
    loop_w = tw + round(width * 0.35)
    surf = pygame.Surface((loop_w, strip), pygame.SRCALPHA, 32)
    surf.blit(pygame.transform.smoothscale(text, (tw, th)), (0, (strip - th) // 2))
    strokes = trace(render_text(title, font, (255, 255, 255), (0, 0, 0)), tw, strip,
                    work_px=max(w, h), thresholds=[110])
    return surf, beam_path([], priority=strokes), loop_w


def build_card(art, title, size, font):
    """Lay out what the vector tube shows for a track: cover above, title below.

    Returns (card, path, marquee): an RGBA surface of `size` (transparent where
    the tube glass shows through), the beam path tracing the same layout in card
    px, and build_marquee()'s result if the title is too long to fit, else None.
    """
    W, H = size
    strip = round(H * 0.13) if title else 0
    art_h = H - strip - (round(H * 0.03) if title else 0)
    card = pygame.Surface((W, H), pygame.SRCALPHA, 32)
    art_strokes, title_strokes, marquee = [], [], None
    if art is not None:
        w, h = art.get_size()
        scale = min(W / w, art_h / h)
        img = pygame.transform.smoothscale(art, (max(1, round(w * scale)), max(1, round(h * scale))))
        card.blit(img, ((W - img.get_width()) // 2, (art_h - img.get_height()) // 2))
        art_strokes = trace(art, W, art_h)
    if title and not title_fits(title, font, W, strip):
        marquee = build_marquee(title, font, W, strip)
    elif title:
        text = render_text(title, font, (235, 240, 236))
        w, h = text.get_size()
        scale = min(W / w, strip / h)
        img = pygame.transform.smoothscale(text, (max(1, round(w * scale)), max(1, round(h * scale))))
        card.blit(img, ((W - img.get_width()) // 2, H - strip + (strip - img.get_height()) // 2))
        traced = trace(render_text(title, font, (255, 255, 255), (0, 0, 0)), W, strip,
                       work_px=max(w, h), thresholds=[110])
        title_strokes = [st + (0, H - strip) for st in traced]
    return card, beam_path(art_strokes, priority=title_strokes), marquee


def update_path(logo_strokes, status, font, box):
    """Beam path for the idle tube during an OTA update: logo, a status line, a progress bar."""
    label = {"downloading": "DOWNLOADING", "installing": "INSTALLING", "installed": "RESTARTING SOON",
             "loading": "LOADING"}.get(status.get("state"), "UPDATING")
    text = f"{label} {status.get('version', '')}".strip()
    traced = trace(render_text(text, font, (255, 255, 255), (0, 0, 0)), box * 0.8, box * 0.08,
                   work_px=max(font.size(text)), thresholds=[110])
    strokes = [st + (box * 0.1, box * 0.58) for st in traced]

    x0, x1, y0, y1 = box * 0.12, box * 0.88, box * 0.72, box * 0.77
    strokes.append(np.array([(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)], dtype=np.float32))
    fill = x0 + (x1 - x0) * min(1.0, max(0.0, float(status.get("progress", 0))))
    if fill > x0 + 2:
        for i, y in enumerate(np.arange(y0 + 3, y1 - 2, 3.0)):   # back-and-forth hatching
            row = [(x0 + 2, y), (fill, y)]
            strokes.append(np.array(row[::-1] if i % 2 else row, dtype=np.float32))
    return beam_path([], priority=logo_strokes + strokes)


def read_update_status(path):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


# ---------------------------------------------------------------------------- shaders
# All passes work in screen pixels with the origin at the top left (pygame's layout);
# textures are sampled with uv = (x / W, 1 - y / H).

FULLSCREEN_VS = """#version 300 es
in vec2 pos;
out vec2 uv;
void main() { uv = pos * 0.5 + 0.5; gl_Position = vec4(pos, 0.0, 1.0); }
"""

DECAY_FS = """#version 300 es
precision highp float;
uniform float keep, keepVec, keepFast;   // per-frame retention: scopes, vector tube, scrolling title
uniform vec4 vecRect, fastRect;
uniform float height;
out vec4 o;
void main() {
    vec2 px = vec2(gl_FragCoord.x, height - gl_FragCoord.y);
    bool vec = all(greaterThanEqual(px, vecRect.xy)) && all(lessThan(px, vecRect.xy + vecRect.zw));
    bool fast = all(greaterThanEqual(px, fastRect.xy)) && all(lessThan(px, fastRect.xy + fastRect.zw));
    o = vec4(0.0, 0.0, 0.0, fast ? keepFast : vec ? keepVec : keep);   // blended as dst * src.a
}
"""

# Expands segment a -> b into a quad around the beam spot (6 vertices per segment).
BEAM_QUAD = """
out vec2 local;
out float len;
out vec2 scr;
void emit(vec2 a, vec2 b, int corner, float sigma, vec2 res) {
    vec2 d = b - a;
    len = length(d);
    vec2 dir = len > 1e-4 ? d / len : vec2(1.0, 0.0);
    vec2 nrm = vec2(-dir.y, dir.x);
    float R = sigma * 4.0;
    float along = (corner == 1 || corner == 2 || corner == 4) ? 1.0 : 0.0;
    float side = (corner == 2 || corner == 4 || corner == 5) ? 1.0 : -1.0;
    local = vec2(mix(-R, len + R, along), side * R);
    vec2 p = mix(a - dir * R, b + dir * R, along) + nrm * side * R;
    scr = p;
    gl_Position = vec4((p / res * 2.0 - 1.0) * vec2(1.0, -1.0), 0.0, 1.0);
}
"""

# Scope traces: two instances (L, R); samples come from a WINDOW x 2 float texture.
BEAM_VS = """#version 300 es
precision highp float;
uniform highp sampler2D samples;
uniform vec4 rects[2];
uniform vec2 res;
uniform float gain, sigma;
uniform int n;
""" + BEAM_QUAD + """
void main() {
    int seg = gl_VertexID / 6, ch = gl_InstanceID;
    vec4 r = rects[ch];
    float mid = r.y + r.w * 0.5, amp = r.w * 0.5 - 6.0, step = r.z / float(n - 1);
    float y0 = texelFetch(samples, ivec2(seg, ch), 0).r;
    float y1 = texelFetch(samples, ivec2(seg + 1, ch), 0).r;
    vec2 a = vec2(r.x + step * float(seg), mid - clamp(y0 * gain, -1.0, 1.0) * amp);
    vec2 b = vec2(a.x + step, mid - clamp(y1 * gain, -1.0, 1.0) * amp);
    emit(a, b, gl_VertexID % 6, sigma, res);
}
"""

# Vector display: segment i runs from point i to point i + 1 of a looping path.
VECTOR_VS = """#version 300 es
precision highp float;
uniform highp sampler2D points;
uniform vec2 origin, res, shift;     // instance i is drawn at origin + i * shift
uniform float sigma;
uniform int count;
const int TEX_W = """ + str(VEC_TEX_W) + """;
""" + BEAM_QUAD + """
vec2 point(int i) {
    return origin + shift * float(gl_InstanceID) + texelFetch(points, ivec2(i % TEX_W, i / TEX_W), 0).rg;
}
void main() {
    int seg = (gl_VertexID / 6) % count;
    emit(point(seg), point((seg + 1) % count), gl_VertexID % 6, sigma, res);
}
"""

# Light from a Gaussian spot swept along the segment at constant speed: the integral of
# exp(-r^2 / 2 sigma^2) over the path, divided by its length (time per segment is fixed).
BEAM_FS = """#version 300 es
precision highp float;
uniform float sigma, energy;
uniform vec4 clip;                    // x range fades out over clipEdge px; clipEdge 0 = no clip
uniform float clipEdge;
in vec2 local;
in float len;
in vec2 scr;
out vec4 o;
float erf_(float x) {
    float x2 = x * x;
    return sign(x) * sqrt(1.0 - exp(-x2 * (1.2732395 + 0.147 * x2) / (1.0 + 0.147 * x2)));
}
void main() {
    float L = max(len, 0.5), s = sigma * 1.4142136;
    float across = exp(-local.y * local.y / (2.0 * sigma * sigma));
    float i = across * (erf_(local.x / s) - erf_((local.x - L) / s)) * 0.5 / L;
    if (clipEdge > 0.0)
        i *= smoothstep(clip.x, clip.x + clipEdge, scr.x) * smoothstep(clip.x + clip.z, clip.x + clip.z - clipEdge, scr.x)
           * step(clip.y, scr.y) * step(scr.y, clip.y + clip.w);
    o = vec4(i * energy, 0.0, 0.0, 1.0);
}
"""

# 4 bilinear taps: averages a 4x4 block of the source when reducing by 4.
DOWN_FS = """#version 300 es
precision mediump float;
uniform sampler2D src;
uniform vec2 texel;
in vec2 uv;
out vec4 o;
void main() {
    o = 0.25 * (texture(src, uv + texel * vec2(-1.0, -1.0)) + texture(src, uv + texel * vec2(1.0, -1.0))
              + texture(src, uv + texel * vec2(-1.0, 1.0)) + texture(src, uv + texel * vec2(1.0, 1.0)));
}
"""

# 9-tap Gaussian in 5 bilinear fetches.
BLUR_FS = """#version 300 es
precision mediump float;
uniform sampler2D src;
uniform vec2 dir;
in vec2 uv;
out vec4 o;
void main() {
    o = texture(src, uv) * 0.2270270
      + (texture(src, uv + dir * 1.3846154) + texture(src, uv - dir * 1.3846154)) * 0.3162162
      + (texture(src, uv + dir * 3.2307692) + texture(src, uv - dir * 3.2307692)) * 0.0702703;
}
"""

COMPOSITE_FS = """#version 300 es
precision highp float;
uniform sampler2D phos, bloom4, bloom8, overlay, art, marquee;
uniform vec4 artFit;                  // cover position on the vector tube, screen px
uniform float artAlpha;
uniform vec4 mqRect;                  // scrolling title strip, screen px; mqLoop 0 = none
uniform float mqScroll, mqLoop, mqEdge;
uniform vec2 res;
uniform vec4 panels[3];               // L scope, vector display, R scope
uniform float glowGain[3];
uniform float curvature, time;
uniform vec3 tint, bg;
in vec2 uv;
out vec4 o;

vec2 uvOf(vec2 px) { return vec2(px.x / res.x, 1.0 - px.y / res.y); }
float hash(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
float roundedBox(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
// Light catching the bevel of an opening; brighter along the top edge.
vec3 rim(float sd, vec2 c) {
    float d = (sd - 0.007) / 0.0035;
    return vec3(0.05, 0.13, 0.08) * exp(-d * d) * (0.7 - 0.35 * c.y);
}

void main() {
    vec2 px = vec2(gl_FragCoord.x, res.y - gl_FragCoord.y);
    float grain = hash(px + fract(time * 7.13) * 91.7) - 0.5;
    vec3 col = bg + tint * texture(bloom8, uvOf(px)).r * 0.12;    // glow spilling onto the bezel

    for (int k = 0; k < 3; k++) {
        vec4 r = panels[k];
        vec2 c = (px - r.xy) / r.zw * 2.0 - 1.0;
        if (abs(c.x) > 1.1 || abs(c.y) > 1.1) continue;
        float sd = roundedBox(c, vec2(1.0), 0.07);
        vec2 w = c * (1.0 + curvature * c.yx * c.yx);           // bulging faceplate
        vec2 s = uvOf(r.xy + (w * 0.5 + 0.5) * r.zw);
        float onTube = step(abs(w.x), 1.0) * step(abs(w.y), 1.0);

        float i = texture(phos, s).r * onTube;
        float glow = (texture(bloom4, s).r * 0.7 + texture(bloom8, s).r * 0.6) * onTube * glowGain[k];
        vec2 ov = texture(overlay, s).rg * onTube;

        vec3 beam = tint * (1.0 - exp(-1.2 * i)) + vec3(0.8, 1.0, 0.85) * smoothstep(1.5, 6.0, i) * 0.7;
        vec3 grat = vec3(0.15, 0.40, 0.24) * ov.r * (0.55 + 1.2 * glow);  // lit by scattered beam light
        vec3 screen = vec3(0.010, 0.026, 0.018) + grat + vec3(0.22, 0.6, 0.36) * ov.g + beam + tint * (1.0 - exp(-glow)) * 0.6;
        if (k == 1 && artAlpha > 0.0) {                       // the cover, under the beam
            vec2 q = (r.xy + (w * 0.5 + 0.5) * r.zw - artFit.xy) / artFit.zw;
            float m = artAlpha * step(0.0, min(q.x, q.y)) * step(max(q.x, q.y), 1.0);
            vec4 a = texture(art, vec2(q.x, 1.0 - q.y));
            screen = mix(screen, a.rgb, m * a.a) + beam * m * a.a;
            vec2 l = r.xy + (w * 0.5 + 0.5) * r.zw - mqRect.xy;
            if (mqLoop > 0.0 && l.y >= 0.0 && l.y < mqRect.w && l.x >= 0.0 && l.x < mqRect.z) {
                vec4 t = texture(marquee, vec2((l.x + mqScroll) / mqLoop, 1.0 - l.y / mqRect.w));
                float e = smoothstep(0.0, mqEdge, l.x) * smoothstep(mqRect.z, mqRect.z - mqEdge, l.x);
                screen = mix(screen, t.rgb, artAlpha * t.a * e);
            }
        }
        screen *= mix(0.5, 1.0, smoothstep(0.0, 0.2, -sd)) * (1.0 - 0.12 * dot(c, c));
        vec2 h = (c - vec2(-0.5, -0.62)) * vec2(1.1, 2.2);
        screen += vec3(0.020, 0.032, 0.028) * exp(-2.0 * dot(h, h));  // reflection on the glass
        screen += grain * 0.014;

        col = mix(col, screen, 1.0 - smoothstep(-0.003, 0.003, sd));
        col += rim(sd, c);
    }

    o = vec4(col + grain / 255.0, 1.0);   // dither so the glow doesn't band on the 8-bit panel
}
"""


class EGLLoader:
    """Resolves GL entry points through EGL so moderngl can attach to SDL's Wayland context."""

    def __init__(self):
        self.egl = ctypes.CDLL("libEGL.so.1")
        self.egl.eglGetProcAddress.restype = ctypes.c_void_p
        self.egl.eglGetProcAddress.argtypes = [ctypes.c_char_p]

    def load_opengl_function(self, name):
        return self.egl.eglGetProcAddress(name.encode()) or 0

    def release(self):
        pass


def set_uniforms(prog, **values):
    for name, value in values.items():
        if name in prog:           # the compiler drops unused uniforms
            prog[name].value = value


def build_overlay(size, panels, font):
    """Static layer: graticule in the red channel, labels in green (sampled through the warp)."""
    W, H = size
    surf = pygame.Surface((W, H))
    for (x0, y0, w, h), label in zip(panels, ("L", "R")):
        for i in range(1, 10):
            x = x0 + w * i // 10
            pygame.draw.line(surf, (255 if i == 5 else 150, 0, 0), (x, y0), (x, y0 + h))
        for i in range(1, 8):
            y = y0 + h * i // 8
            pygame.draw.line(surf, (255 if i == 4 else 150, 0, 0), (x0, y), (x0 + w, y))
        cx, cy = x0 + w // 2, y0 + h // 2
        for i in range(1, 50):               # minor ticks on the centre axes, 5 per division
            if i % 5:
                x = x0 + w * i // 50
                pygame.draw.line(surf, (220, 0, 0), (x, cy - 4), (x, cy + 4))
        for i in range(1, 40):
            if i % 5:
                y = y0 + h * i // 40
                pygame.draw.line(surf, (220, 0, 0), (cx - 4, y), (cx + 4, y))
        surf.blit(font.render(label, True, (0, 255, 0)), (x0 + 24, y0 + 18))
    return pygame.image.tobytes(surf, "RGBA", True)


class Renderer:
    def __init__(self, ctx, size, panels, vec_rect, vec_box, overlay, args):
        self.ctx, self.size, self.args = ctx, size, args
        self.panels, self.vec_rect = panels, vec_rect
        W, H = size

        def tex(sz, comps, dtype="f2", data=None):
            t = ctx.texture(sz, comps, data, dtype=dtype)
            t.repeat_x = t.repeat_y = False
            return t

        self.phos = tex((W, H), 1)
        self.b4 = [tex((W // 4, H // 4), 1) for _ in range(2)]
        self.b8 = [tex((W // 8, H // 8), 1) for _ in range(2)]
        self.fbo_phos = ctx.framebuffer([self.phos])
        self.fbo_b4 = [ctx.framebuffer([t]) for t in self.b4]
        self.fbo_b8 = [ctx.framebuffer([t]) for t in self.b8]
        for f in [self.fbo_phos, *self.fbo_b4, *self.fbo_b8]:
            f.use()
            ctx.clear()

        self.samples = tex((WINDOW, CHANNELS), 1, "f4")
        self.samples.filter = (moderngl.NEAREST, moderngl.NEAREST)
        self.overlay = tex((W, H), 4, "f1", overlay)
        self.points = None             # vector path texture
        self.vec_count = 0
        self.vec_spacing = VEC_SPACING
        self.vec_head = 0.0            # beam position along the path, in points
        self.vec_period = VEC_INTRO    # seconds per full redraw (slow on a new picture)
        self.vec_origin = (vec_rect.x + (vec_rect.w - vec_box) / 2, vec_rect.y + (vec_rect.h - vec_box) / 2)
        self.vec_box = vec_box
        self.art = None                # cover texture
        self.art_fit = (0.0, 0.0, 1.0, 1.0)
        self.art_shown = -1e9          # when the current cover arrived
        self.vec_start = 0.0           # when the beam starts tracing the current path
        self.blank = tex((1, 1), 4, "f1", bytes(4))
        self.mq = None                 # scrolling title: (texture, points texture, count, spacing, loop_w)
        self.mq_rect = (0.0, 0.0, 0.0, 0.0)

        tri = ctx.buffer(np.array([-1, -1, 3, -1, -1, 3], dtype="f4"))
        prog = lambda fs, vs=FULLSCREEN_VS: ctx.program(vertex_shader=vs, fragment_shader=fs)
        self.p_decay, self.p_down, self.p_blur, self.p_comp = (
            prog(DECAY_FS), prog(DOWN_FS), prog(BLUR_FS), prog(COMPOSITE_FS))
        self.p_beam = prog(BEAM_FS, BEAM_VS)
        self.p_vec = prog(BEAM_FS, VECTOR_VS)
        self.p_mq = prog(BEAM_FS, VECTOR_VS)
        self.quad = {p: ctx.vertex_array(p, [(tri, "2f", "pos")])
                     for p in (self.p_decay, self.p_down, self.p_blur, self.p_comp)}
        self.beam = ctx.vertex_array(self.p_beam, [])
        self.vec = ctx.vertex_array(self.p_vec, [])
        self.mq_vao = ctx.vertex_array(self.p_mq, [])

        set_uniforms(self.p_beam, samples=0, rects=[tuple(map(float, p)) for p in panels],
                     res=(float(W), float(H)), gain=args.gain, sigma=args.beam, n=WINDOW)
        set_uniforms(self.p_vec, points=0, origin=self.vec_origin,
                     res=(float(W), float(H)), sigma=args.vector_beam)
        set_uniforms(self.p_decay, vecRect=tuple(map(float, vec_rect)), height=float(H))
        set_uniforms(self.p_down, src=0)
        set_uniforms(self.p_blur, src=0)
        tint = tuple(int(args.color[i:i + 2], 16) / 255 for i in (0, 2, 4))
        tubes = [panels[0], tuple(vec_rect), panels[1]]
        set_uniforms(self.p_mq, points=0, res=(float(W), float(H)), sigma=args.vector_beam,
                     clipEdge=float(MARQUEE_EDGE))
        set_uniforms(self.p_comp, phos=0, bloom4=1, bloom8=2, overlay=3, art=4, marquee=5, mqEdge=float(MARQUEE_EDGE),
                     res=(float(W), float(H)), panels=[tuple(map(float, p)) for p in tubes],
                     glowGain=[1.0, args.vector_glow, 1.0],
                     curvature=args.curvature, tint=tint, bg=tuple(c / 255 for c in BG))

    def _texture(self, surf, repeat=False):
        t = self.ctx.texture(surf.get_size(), 4, pygame.image.tobytes(surf, "RGBA", True))
        t.build_mipmaps()
        t.filter = (moderngl.LINEAR_MIPMAP_LINEAR, moderngl.LINEAR)
        t.repeat_x, t.repeat_y = repeat, False
        return t

    def _points(self, points):
        rows = -(-len(points) // VEC_TEX_W)
        data = np.zeros((rows * VEC_TEX_W, 2), dtype=np.float32)
        data[:len(points)] = points
        t = self.ctx.texture((VEC_TEX_W, rows), 2, data.tobytes(), dtype="f4")
        t.filter = (moderngl.NEAREST, moderngl.NEAREST)
        return t

    def set_art(self, surf, path, marquee=None):
        """Show a card (from build_card) alone for a moment, then trace `path` over it while it fades."""
        if self.art:
            self.art.release()
            self.art = None
        now = time.monotonic()
        if surf is not None:
            w, h = surf.get_size()
            self.art = self._texture(surf)
            self.art_fit = (*self.vec_origin, w, h)          # cards are vec_box square
            self.art_shown = now
        self.vec_start = now + (ART_HOLD if surf is not None else 0.0)
        if self.mq:
            self.mq[0].release()
            self.mq[1].release()
            self.mq = None
        if marquee and marquee[1]:
            text, (points, spacing), loop_w = marquee
            self.mq = (self._texture(text, repeat=True), self._points(points), len(points), spacing, loop_w)
            x0, y0 = self.vec_origin
            self.mq_rect = (x0, y0 + self.vec_box - text.get_height(), self.vec_box, text.get_height())
        self.set_path(path)

    def marquee_scroll(self, now):
        # Starts with the text just clear of the left edge fade.
        return (max(0.0, now - self.art_shown - MARQUEE_PAUSE) * MARQUEE_SPEED - MARQUEE_EDGE) % self.mq[4]

    def art_alpha(self, now):
        if not self.art:
            return 0.0
        t = now - self.art_shown
        fade_in = min(1.0, t / ART_IN)
        out = min(1.0, max(0.0, (t - ART_HOLD) / ART_OUT))
        return fade_in * (1.0 - out * out * (3 - 2 * out))

    def set_path(self, art, intro=True):
        """Load a (points, spacing) path from beam_path(); a new picture is traced slowly first."""
        if self.points:
            self.points.release()
            self.points = None
        self.vec_count, self.vec_head = 0, 0.0
        self.vec_period = VEC_INTRO if intro else self.args.vector_refresh / 1000
        if art:                        # None: nothing to trace (a scrolling title alone)
            points, self.vec_spacing = art
            self.points = self._points(points)
            self.vec_count = len(points)

    def _pass(self, prog, fbo, **uniforms):
        fbo.use()
        set_uniforms(prog, **uniforms)
        self.quad[prog].render(moderngl.TRIANGLES, vertices=3)

    def frame(self, windows, dt):
        ctx, W, H = self.ctx, *self.size
        keep = math.exp(-dt * 1000 / self.args.persistence)
        vec_tau = self.args.vector_persistence / 1000
        keep_mq = math.exp(-dt * 1000 / MARQUEE_PERSIST)

        # Phosphor: fade what's there, then add this sweep's light.
        ctx.enable(moderngl.BLEND)
        ctx.blend_func = moderngl.ZERO, moderngl.SRC_ALPHA
        self._pass(self.p_decay, self.fbo_phos, keep=keep, keepVec=math.exp(-dt / vec_tau),
                   keepFast=keep_mq, fastRect=self.mq_rect if self.mq else (0.0, 0.0, 0.0, 0.0))
        ctx.blend_func = moderngl.ONE, moderngl.ONE
        self.samples.write(np.ascontiguousarray(windows.T, dtype=np.float32))
        self.samples.use(0)
        # A flat trace settles at `intensity` regardless of persistence or segment spacing.
        step = self.panels[0][2] / (WINDOW - 1)
        set_uniforms(self.p_beam, energy=self.args.intensity * step * (1 - keep))
        self.beam.render(moderngl.TRIANGLES, vertices=6 * (WINDOW - 1), instances=CHANNELS)

        # Vector display: the beam advances along the path, redrawing it once per period.
        # A stroke peaks at `intensity` when redrawn and has faded to exp(-T/tau) by the next pass.
        if self.vec_count and time.monotonic() >= self.vec_start:
            start = int(self.vec_head)
            self.vec_head += self.vec_count * dt / self.vec_period
            end = int(self.vec_head)
            if self.vec_head >= self.vec_count:
                self.vec_head -= self.vec_count
                self.vec_period = self.args.vector_refresh / 1000
            if end > start:
                self.points.use(0)
                refresh = self.args.vector_refresh / 1000
                set_uniforms(self.p_vec, count=self.vec_count, energy=self.args.vector_intensity
                             * self.vec_spacing * (1 - math.exp(-refresh / vec_tau)))
                self.vec.render(moderngl.TRIANGLES, vertices=6 * (end - start), first=6 * start)

        # Scrolling title: redrawn whole every frame (two copies, one loop apart) so it
        # moves smoothly; it fades in as the cover fades out.
        now = time.monotonic()
        if self.mq and now >= self.vec_start:
            text, points, count, spacing, loop_w = self.mq
            x, y, w, h = self.mq_rect
            points.use(0)
            set_uniforms(self.p_mq, origin=(x - self.marquee_scroll(now), y), shift=(float(loop_w), 0.0),
                         count=count, clip=self.mq_rect, energy=self.args.vector_intensity * spacing
                         * (1 - keep_mq) * (1 - self.art_alpha(now)))
            self.mq_vao.render(moderngl.TRIANGLES, vertices=6 * (count - 1), instances=2)
        ctx.disable(moderngl.BLEND)

        # Bloom: 1/4 and 1/8 resolution, each blurred separably.
        self.phos.use(0)
        self._pass(self.p_down, self.fbo_b4[0], texel=(1 / W, 1 / H))
        self.b4[0].use(0)
        self._pass(self.p_blur, self.fbo_b4[1], dir=(4 / W, 0.0))
        self.b4[1].use(0)
        self._pass(self.p_blur, self.fbo_b4[0], dir=(0.0, 4 / H))
        self.b4[0].use(0)
        self._pass(self.p_down, self.fbo_b8[0], texel=(2 / W, 2 / H))
        self.b8[0].use(0)
        self._pass(self.p_blur, self.fbo_b8[1], dir=(8 / W, 0.0))
        self.b8[1].use(0)
        self._pass(self.p_blur, self.fbo_b8[0], dir=(0.0, 8 / H))

        # Composite to the screen.
        self.phos.use(0)
        self.b4[0].use(1)
        self.b8[0].use(2)
        self.overlay.use(3)
        (self.art or self.blank).use(4)
        (self.mq[0] if self.mq else self.blank).use(5)
        self._pass(self.p_comp, ctx.screen, time=now % 1000, artFit=self.art_fit, artAlpha=self.art_alpha(now),
                   mqRect=self.mq_rect, mqLoop=float(self.mq[4]) if self.mq else 0.0,
                   mqScroll=self.marquee_scroll(now) if self.mq else 0.0)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--device", default="@DEFAULT_MONITOR@",
                    help="PulseAudio/PipeWire source to capture (default: monitor of default sink)")
    ap.add_argument("--gain", type=float, default=2.0, help="vertical gain (1.0 = full scale fills panel)")
    ap.add_argument("--persistence", type=float, default=70,
                    help="phosphor decay time constant in ms")
    ap.add_argument("--intensity", type=float, default=4.0, help="beam brightness of a flat trace")
    ap.add_argument("--beam", type=float, default=1.3, help="beam spot radius (Gaussian sigma) in px")
    ap.add_argument("--curvature", type=float, default=0.035, help="CRT faceplate bulge")
    ap.add_argument("--vector-refresh", type=float, default=120,
                    help="ms for the vector display to redraw the whole picture")
    ap.add_argument("--vector-persistence", type=float, default=450,
                    help="vector display phosphor decay time constant in ms")
    ap.add_argument("--vector-intensity", type=float, default=2.0, help="vector stroke brightness")
    ap.add_argument("--vector-beam", type=float, default=0.8, help="vector beam spot radius in px")
    ap.add_argument("--vector-glow", type=float, default=0.6, help="vector tube bloom strength")
    ap.add_argument("--color", default="40ff70", help="phosphor colour as hex RGB (P31 green)")
    ap.add_argument("--metadata", default="/tmp/xanadu-metadata",
                    help="shairport-sync metadata pipe (for album art)")
    ap.add_argument("--windowed", action="store_true")
    ap.add_argument("--demo", action="store_true", help="draw a synthetic signal instead of capturing")
    ap.add_argument("--art", help="show this image as the album art (testing)")
    ap.add_argument("--title", help="with --art, the track title to show (testing)")
    ap.add_argument("--art-every", type=float, help="with --art, replay the cover sequence every N s")
    ap.add_argument("--screenshot", help="save a PNG after --frames frames and exit")
    ap.add_argument("--frames", type=int, default=120)
    ap.add_argument("--stats", action="store_true", help="print frame rate and CPU time every 5 s")
    ap.add_argument("--update-status", default=UPDATE_STATUS,
                    help="OTA progress file to show on the idle tube (also used to render the boot splash)")
    args = ap.parse_args()

    # Only display + font: pygame.init() would also open an (idle) audio output stream.
    pygame.display.init()
    pygame.font.init()
    pygame.display.gl_set_attribute(pygame.GL_CONTEXT_PROFILE_MASK, pygame.GL_CONTEXT_PROFILE_ES)
    pygame.display.gl_set_attribute(pygame.GL_CONTEXT_MAJOR_VERSION, 3)
    pygame.display.gl_set_attribute(pygame.GL_CONTEXT_MINOR_VERSION, 1)
    flags = pygame.OPENGL | pygame.DOUBLEBUF | (0 if args.windowed else pygame.FULLSCREEN)
    pygame.display.set_mode((1920, 515), flags, vsync=1)
    pygame.display.set_caption("Xanadu Scope")
    pygame.mouse.set_visible(False)
    ctx = moderngl.create_context(require=310, context=EGLLoader())
    open(READY_FLAG, "w").close()
    W, H = ctx.screen.size
    font = pygame.font.SysFont("monospace", 20, bold=True)

    # Layout: [ L scope ][ vector display (square) ][ R scope ]
    pad = 16
    art_size = H - pad * 2
    panel_w = (W - art_size - pad * 4) // 2
    panels = [(pad, pad, panel_w, art_size),
              (pad * 3 + panel_w + art_size, pad, panel_w, art_size)]
    vec_rect = pygame.Rect(pad * 2 + panel_w, pad, art_size, art_size)
    vec_box = int(art_size * 0.86)          # keep the picture clear of the curved edges

    renderer = Renderer(ctx, (W, H), panels, vec_rect, vec_box, build_overlay((W, H), panels, font), args)

    # Idle picture: the name, traced like any cover.
    name = render_text("XANADU", pygame.font.SysFont("monospace", 72, bold=True), (255, 255, 255), (0, 0, 0))
    idle = beam_path(trace(name, vec_box, vec_box))
    # During an update the logo moves up to make room for the status (see update_path()).
    update_logo = [st + (0, vec_box * 0.2) for st in trace(name, vec_box, vec_box * 0.3)]

    title_font = pygame.font.SysFont("dejavusans,ubuntu,sans", 64, bold=True)
    build = lambda pict, title: build_card(pict, title, (vec_box, vec_box), title_font)
    meta = Metadata(args.metadata, "/tmp/xanadu-metadata.json", build)
    meta.start()
    art_version = -1
    update, update_mtime, update_checked, showing_art = None, None, 0.0, False

    def idle_path():
        return update_path(update_logo, update, title_font, vec_box) if update else idle

    def show(art):
        nonlocal showing_art
        showing_art = art is not None
        if art is None:
            renderer.set_art(None, idle_path())
        else:
            card, path, marquee = art
            renderer.set_art(card, path if path or marquee else idle, marquee)

    if args.art:
        test_card = build(Metadata._prepare(pygame.image.load(args.art)), args.title)
        show(test_card)

    source = DemoSignal() if args.demo else Capture(args.device)
    if isinstance(source, Capture):
        source.start()

    frames, last, stat_t, stat_n, stat_cpu = 0, time.monotonic(), time.monotonic(), 0, 0.0
    running = True
    while running:
        for ev in pygame.event.get():
            if ev.type == pygame.QUIT or (ev.type == pygame.KEYDOWN and ev.key in (pygame.K_ESCAPE, pygame.K_q)):
                running = False

        now = time.monotonic()
        dt, last = min(now - last, 0.1), now
        cpu0 = time.process_time()

        if args.art and args.art_every and now - renderer.art_shown >= args.art_every:
            show(test_card)
        if not args.art:
            art, version = meta.latest()
            if version != art_version:
                art_version = version
                show(art)

        if now - update_checked >= 0.5:                  # OTA progress, shown on the idle tube
            update_checked = now
            try:
                mtime = os.stat(args.update_status).st_mtime
            except OSError:
                mtime = None
            if mtime != update_mtime:
                update_mtime, update = mtime, read_update_status(args.update_status) if mtime else None
                if not showing_art:
                    renderer.set_path(idle_path(), intro=False)

        samples = source.latest(WINDOW * 3)
        windows = np.stack([triggered_window(samples[:, ch]) for ch in range(CHANNELS)], axis=1)
        renderer.frame(windows, dt)
        frames += 1

        if args.screenshot and frames >= args.frames:
            data = ctx.screen.read(components=4)      # GLES only guarantees RGBA readback
            pygame.image.save(pygame.image.frombytes(data, (W, H), "RGBA", True), args.screenshot)
            running = False

        pygame.display.flip()        # vsync paces the loop

        stat_cpu += time.process_time() - cpu0
        stat_n += 1
        if args.stats and now - stat_t >= 5:
            print(f"{stat_n / (now - stat_t):.1f} fps, {stat_cpu / stat_n * 1000:.1f} ms CPU/frame", flush=True)
            stat_t, stat_n, stat_cpu = now, 0, 0.0

    source.stop()
    pygame.quit()


if __name__ == "__main__":
    main()
