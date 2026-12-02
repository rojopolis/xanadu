#!/usr/bin/env python3
"""Endless AI-generated ambient trip-hop for the Xanadu prototype.

Stable Audio Open Small runs ~9x slower than real time on the Pi 5, so instead
of streaming live this keeps two loops going:

  generator - continuously renders new ~11 s clips (low priority) into a library
  player    - streams clips from the library with equal-power crossfades,
              favouring the newest, and fades out while AirPlay/Bluetooth play
"""

import argparse
import json
import multiprocessing
import os
import random
import subprocess
import threading
import time
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy.signal import butter, sosfilt

SAMPLE_RATE = 44100
CHANNELS = 2

BASE = "trip-hop, 88 BPM, D minor"
LAYERS = [
    "dusty breakbeat drums, deep sub bass, mellow Rhodes chords, vinyl crackle",
    "slow swung hip-hop drums, warm upright bass, dark atmospheric pads, tape hiss",
    "laid-back boom bap groove, muted guitar, analog synth pad, smoky lounge mood",
    "downtempo beat, deep bassline, haunting strings, distant vocal chops, reverb",
    "brushed drums, subby bass, electric piano, melancholic cinematic atmosphere",
    "minimal broken beat, rumbling bass, glassy bells, rainy late-night ambience",
]


def prompt_for(rng):
    return f"{BASE}, {rng.choice(LAYERS)}"


class Library:
    def __init__(self, root):
        self.root = Path(root)
        self.root.mkdir(parents=True, exist_ok=True)

    def clips(self):
        return sorted(self.root.glob("*.flac"), key=lambda p: p.stat().st_mtime)

    def add(self, audio, meta):
        stamp = time.strftime("%Y%m%d-%H%M%S")
        path = self.root / f"{stamp}-{meta['seed']}.flac"
        tmp = path.with_suffix(".tmp.flac")
        sf.write(tmp, audio.T, SAMPLE_RATE)
        os.replace(tmp, path)
        path.with_suffix(".json").write_text(json.dumps(meta, indent=2))
        return path

    def pick(self, rng, avoid=None):
        clips = [c for c in self.clips() if c != avoid] or self.clips()
        if not clips:
            return None
        # Weight towards recent clips so the music keeps evolving.
        weights = np.linspace(1.0, 4.0, len(clips))
        return rng.choices(clips, weights=weights)[0]


def generator_loop(lib, model_dir, threads, seconds):
    from sao import StableAudioSmall    # heavy import; keep the player responsive
    os.nice(10)
    model = StableAudioSmall(model_dir, threads=threads)
    rng = random.Random()
    while True:
        prompt = prompt_for(rng)
        seed = rng.randrange(2**31)
        audio, timings = model.generate(prompt, seconds=seconds, seed=seed)
        path = lib.add(audio, {"prompt": prompt, "seed": seed,
                               "timings": {k: round(v, 2) for k, v in timings.items()}})
        print(f"generated {path.name} in {sum(timings.values()):.0f}s: {prompt}", flush=True)


def other_audio_playing():
    """True when AirPlay/Bluetooth (or any other stream) is playing to the sink."""
    out = subprocess.run(["pactl", "list", "sink-inputs"], capture_output=True, text=True).stdout
    for block in out.split("Sink Input #")[1:]:
        if "Corked: no" in block and "Xanadu Ambient" not in block:
            return True
    return False


class Player:
    def __init__(self, lib, crossfade, gain, highpass):
        self.lib = lib
        self.xf = int(crossfade * SAMPLE_RATE)
        self.gain = gain
        self.level = 1.0            # ducking level, ramps between 0 and 1
        self.ducked = False
        # High-pass to spare the small speakers deep kick/sub energy until a sub is connected.
        self.hp = butter(2, highpass, btype="highpass", fs=SAMPLE_RATE, output="sos") if highpass else None
        self.hp_state = np.zeros((self.hp.shape[0], 2, CHANNELS)) if highpass else None
        self.proc = subprocess.Popen(
            ["pacat", "--playback", "--raw", "--format=float32le", f"--rate={SAMPLE_RATE}",
             f"--channels={CHANNELS}", "--latency-msec=500",
             "--client-name=Xanadu Ambient", "--stream-name=Xanadu Ambient"],
            stdin=subprocess.PIPE)
        threading.Thread(target=self._watch_others, daemon=True).start()

    def _watch_others(self):
        while True:
            self.ducked = other_audio_playing()
            time.sleep(1)

    def _write(self, frames):
        if self.hp is not None:
            frames, self.hp_state = sosfilt(self.hp, frames, axis=0, zi=self.hp_state)
        # Ramp the ducking level per 50 ms block for smooth fades.
        block = SAMPLE_RATE // 20
        step = 1.0 / 40             # ~2 s fade
        for i in range(0, len(frames), block):
            chunk = frames[i:i + block]
            target = 0.0 if self.ducked else 1.0
            start = self.level
            self.level = min(1.0, self.level + step) if target > start else max(0.0, self.level - step)
            ramp = np.linspace(start, self.level, len(chunk), dtype=np.float32)[:, None]
            self.proc.stdin.write((chunk * ramp * self.gain).astype(np.float32).tobytes())

    def run(self):
        rng = random.Random()
        fade_in = np.sin(np.linspace(0, np.pi / 2, self.xf, dtype=np.float32))[:, None]
        fade_out = np.cos(np.linspace(0, np.pi / 2, self.xf, dtype=np.float32))[:, None]
        tail, current = None, None
        while True:
            current = self.lib.pick(rng, avoid=current)
            if current is None:
                time.sleep(2)
                continue
            audio, _ = sf.read(current, dtype="float32", always_2d=True)
            if len(audio) < self.xf * 3:
                continue
            if tail is not None:
                audio[:self.xf] = audio[:self.xf] * fade_in + tail * fade_out
            self._write(audio[:-self.xf])
            tail = audio[-self.xf:].copy()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--library", default=os.path.expanduser("~/.local/share/xanadu/ambient"))
    ap.add_argument("--models", default="/opt/xanadu/models/stable-audio-open-small/tflite-arm-path")
    ap.add_argument("--threads", type=int, default=3, help="CPU threads for generation (leave one for UI)")
    ap.add_argument("--seconds", type=float, default=11.0)
    ap.add_argument("--crossfade", type=float, default=2.5)
    ap.add_argument("--gain", type=float, default=0.2, help="output level; the sink is at 100%%, so keep this low")
    ap.add_argument("--highpass", type=float, default=50.0, help="high-pass cutoff in Hz (0 = off)")
    ap.add_argument("--no-generate", action="store_true", help="only play the existing library")
    args = ap.parse_args()

    lib = Library(args.library)
    if not args.no_generate:
        # Separate process: generation saturates CPU and would starve the player thread (GIL).
        multiprocessing.Process(target=generator_loop, daemon=True,
                                args=(lib, args.models, args.threads, args.seconds)).start()
    Player(lib, args.crossfade, args.gain, args.highpass).run()


if __name__ == "__main__":
    main()
