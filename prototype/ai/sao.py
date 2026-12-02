"""Stable Audio Open Small text-to-audio on CPU via LiteRT (Arm-optimized TFLite graphs).

Python port of Arm's audiogen pipeline (ML-examples/kleidiai-examples/audiogen):
SentencePiece/T5 tokenize -> conditioners -> 8-step ping-pong rectified-flow
sampler over the int8 DiT -> autoencoder decode. Output is 44.1 kHz stereo,
524288 samples (~11.9 s).
"""

import os
import time

import numpy as np
import sentencepiece as spm
from ai_edge_litert.interpreter import Interpreter

SAMPLE_RATE = 44100
LATENT_SHAPE = (1, 64, 256)

# Tensor order, from audiogen.cpp.
T5_IDS, T5_MASK, T5_SECONDS = 0, 1, 2
T5_CROSS_OUT, T5_GLOBAL_OUT = 0, 2
DIT_X, DIT_T, DIT_CROSS, DIT_GLOBAL = 0, 1, 2, 3

LOGSNR_MAX = -6.0
LOGSNR_END = 2.0


class StableAudioSmall:
    def __init__(self, model_dir, threads=4):
        load = lambda name: Interpreter(model_path=os.path.join(model_dir, name), num_threads=threads)
        self.t5 = load("conditioners_float32.tflite")
        self.dit = load("dit_model.tflite")
        self.decoder = load("autoencoder_model.tflite")
        for m in (self.t5, self.dit, self.decoder):
            m.allocate_tensors()
        self.sp = spm.SentencePieceProcessor(model_file=os.path.join(model_dir, "spiece.model"))

    @staticmethod
    def _io(interp):
        return interp.get_input_details(), interp.get_output_details()

    def _condition(self, prompt, seconds):
        ins, outs = self._io(self.t5)
        n = ins[T5_IDS]["shape"][1]
        ids = self.sp.encode(prompt)
        if not ids or ids[-1] != 1:
            ids.append(1)                       # T5 end-of-sequence
        ids = ids[:n]
        id_buf = np.zeros((1, n), dtype=ins[T5_IDS]["dtype"])
        mask = np.zeros((1, n), dtype=ins[T5_MASK]["dtype"])
        id_buf[0, :len(ids)] = ids
        mask[0, :len(ids)] = 1
        self.t5.set_tensor(ins[T5_IDS]["index"], id_buf)
        self.t5.set_tensor(ins[T5_MASK]["index"], mask)
        self.t5.set_tensor(ins[T5_SECONDS]["index"], np.array([seconds], dtype=np.float32))
        self.t5.invoke()
        return (self.t5.get_tensor(outs[T5_CROSS_OUT]["index"]),
                self.t5.get_tensor(outs[T5_GLOBAL_OUT]["index"]))

    @staticmethod
    def _sigmas(steps):
        t = 1.0 / (1.0 + np.exp(np.linspace(LOGSNR_MAX, LOGSNR_END, steps + 1)))
        t[0], t[-1] = 1.0, 0.0
        return t.astype(np.float32)

    def generate(self, prompt, seconds=11.0, steps=8, seed=None):
        """Return (stereo float32 array of shape [2, N], timings dict)."""
        rng = np.random.default_rng(seed)
        timings = {}
        t0 = time.perf_counter()
        cross, glob = self._condition(prompt, seconds)
        timings["conditioner"] = time.perf_counter() - t0

        ins, outs = self._io(self.dit)
        self.dit.set_tensor(ins[DIT_CROSS]["index"], cross)
        self.dit.set_tensor(ins[DIT_GLOBAL]["index"], glob)
        x = rng.standard_normal(LATENT_SHAPE).astype(np.float32)
        sig = self._sigmas(steps)
        t0 = time.perf_counter()
        for i in range(steps):
            self.dit.set_tensor(ins[DIT_X]["index"], x)
            self.dit.set_tensor(ins[DIT_T]["index"], np.array([sig[i]], dtype=np.float32))
            self.dit.invoke()
            v = self.dit.get_tensor(outs[0]["index"])
            denoised = x - sig[i] * v
            x = ((1.0 - sig[i + 1]) * denoised
                 + sig[i + 1] * rng.standard_normal(LATENT_SHAPE).astype(np.float32))
        timings["dit"] = time.perf_counter() - t0

        dins, douts = self._io(self.decoder)
        t0 = time.perf_counter()
        self.decoder.set_tensor(dins[0]["index"], x)
        self.decoder.invoke()
        audio = self.decoder.get_tensor(douts[0]["index"]).reshape(2, -1)
        timings["decoder"] = time.perf_counter() - t0

        n = min(audio.shape[1], int(seconds * SAMPLE_RATE))
        return np.clip(audio[:, :n], -1.0, 1.0), timings
