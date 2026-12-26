#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Deterministic terracotta-flute UI chime generator for Claysong.

Pure Python 3 standard library (wave, math, struct).
Synthesizes three short, original, warm clay-vessel-flute UI chimes into
art/audio/ as 16-bit signed PCM mono WAV files at 44.1 kHz (< 0.6 s each).
All generated audio files are dedicated to the public domain under CC0-1.0.

Usage:
    python3 generate_chimes.py          # Generate WAV files and validate
    python3 generate_chimes.py --check  # Verify existing WAV files match output
"""

from __future__ import annotations

import argparse
import io
import math
import struct
import sys
import wave
from pathlib import Path
from typing import Dict, List, Tuple

ART_DIR = Path(__file__).resolve().parent
AUDIO_DIR = ART_DIR / "audio"

SAMPLE_RATE = 44100
SAMPLE_WIDTH = 2  # 16-bit signed PCM
CHANNELS = 1
MAX_DURATION_S = 0.60
PEAK_TARGET = 0.72  # ~ -2.85 dBFS headroom


def synth_clay_note(
    freq_hz: float,
    duration_s: float,
    amplitude: float = 1.0,
    attack_s: float = 0.022,
    release_s: float = 0.075,
    brightness: float = 0.14,
) -> List[float]:
    """Synthesize a single warm globular clay vessel flute note.

    Models a Helmholtz-style vessel resonance: strong fundamental, gentle 2nd
    and 3rd harmonics, subtle breath-onset pitch settling, and cosine-tapered
    soft attack/release envelope.
    """
    n_samples = int(round(duration_s * SAMPLE_RATE))
    attack_n = max(1, int(round(attack_s * SAMPLE_RATE)))
    release_n = max(1, int(round(release_s * SAMPLE_RATE)))
    samples: List[float] = []
    phase = 0.0

    for i in range(n_samples):
        t = i / SAMPLE_RATE

        # Gentle breath-onset pitch settling (+1.0% decaying over ~18 ms)
        glide = 1.0 + 0.010 * math.exp(-t / 0.014)
        # Subtle warm vibrato (5.2 Hz, very small depth)
        vibrato = 1.0 + 0.0025 * math.sin(2.0 * math.pi * 5.2 * t) * min(1.0, t / 0.08)
        inst_freq = freq_hz * glide * vibrato
        phase += 2.0 * math.pi * inst_freq / SAMPLE_RATE

        # Soft cosine attack and release envelope + gentle natural decay
        if i < attack_n:
            env = 0.5 * (1.0 - math.cos(math.pi * i / attack_n))
        elif i >= n_samples - release_n:
            rem = n_samples - 1 - i
            env = 0.5 * (1.0 - math.cos(math.pi * rem / release_n))
        else:
            env = 1.0

        decay = math.exp(-t * 2.4)
        harm_decay = math.exp(-t * 5.2)

        # Globular vessel flute harmonic blend
        val = (
            1.00 * math.sin(phase)
            + brightness * harm_decay * math.sin(2.0 * phase + 0.15)
            + (brightness * 0.28) * harm_decay * math.sin(3.0 * phase + 0.30)
        )
        samples.append(val * env * decay * amplitude)

    return samples


def mix_notes(
    total_duration_s: float,
    events: List[Tuple[float, float, float, float, float]],
) -> List[float]:
    """Mix note events (start_s, freq_hz, dur_s, amp, brightness) and normalize."""
    total_samples = int(round(total_duration_s * SAMPLE_RATE))
    buf = [0.0] * total_samples

    for start_s, freq_hz, dur_s, amp, brightness in events:
        note = synth_clay_note(
            freq_hz=freq_hz,
            duration_s=dur_s,
            amplitude=amp,
            brightness=brightness,
        )
        offset = int(round(start_s * SAMPLE_RATE))
        for idx, val in enumerate(note):
            pos = offset + idx
            if 0 <= pos < total_samples:
                buf[pos] += val

    # Ensure click-free fade-out on final 6 ms of buffer
    tail_n = min(total_samples, int(round(0.006 * SAMPLE_RATE)))
    for i in range(tail_n):
        pos = total_samples - 1 - i
        buf[pos] *= i / max(1, tail_n)

    peak = max((abs(s) for s in buf), default=0.0)
    if peak > 0.0:
        scale = PEAK_TARGET / peak
        buf = [s * scale for s in buf]

    return buf


def encode_wav_bytes(samples: List[float]) -> bytes:
    """Encode normalized float samples [-1.0, 1.0] into 16-bit mono PCM WAV bytes."""
    pcm = bytearray()
    for s in samples:
        clamped = max(-1.0, min(1.0, s))
        pcm.extend(struct.pack("<h", int(round(clamped * 32767.0))))

    out = io.BytesIO()
    with wave.open(out, "wb") as wf:
        wf.setnchannels(CHANNELS)
        wf.setsampwidth(SAMPLE_WIDTH)
        wf.setframerate(SAMPLE_RATE)
        wf.writeframes(bytes(pcm))
    return out.getvalue()


def build_all_chimes() -> Dict[Path, bytes]:
    # 1. ui_confirm.wav: Warm rising two-note fourth (D5 -> G5), 0.34 s
    confirm_samples = mix_notes(
        0.34,
        [
            (0.00, 587.33, 0.16, 0.85, 0.14),
            (0.10, 783.99, 0.23, 1.00, 0.16),
        ],
    )

    # 2. ui_ready.wav: Warm rising three-note triad (C5 -> E5 -> G5), 0.52 s
    ready_samples = mix_notes(
        0.52,
        [
            (0.00, 523.25, 0.18, 0.80, 0.13),
            (0.11, 659.25, 0.18, 0.90, 0.15),
            (0.22, 783.99, 0.29, 1.00, 0.16),
        ],
    )

    # 3. ui_error.wav: Soft descending two-note interval (E5 -> C#5), 0.38 s
    error_samples = mix_notes(
        0.38,
        [
            (0.00, 659.25, 0.16, 0.90, 0.10),
            (0.12, 554.37, 0.25, 0.85, 0.08),
        ],
    )

    return {
        AUDIO_DIR / "ui_confirm.wav": encode_wav_bytes(confirm_samples),
        AUDIO_DIR / "ui_ready.wav": encode_wav_bytes(ready_samples),
        AUDIO_DIR / "ui_error.wav": encode_wav_bytes(error_samples),
    }


def validate_wav(path: Path, expected_bytes: bytes) -> List[str]:
    errors: List[str] = []
    if not path.exists():
        return [f"Missing WAV file: {path}"]

    actual_bytes = path.read_bytes()
    if actual_bytes != expected_bytes:
        errors.append(f"WAV file differs from deterministic generator output: {path}")

    try:
        with wave.open(str(path), "rb") as wf:
            nchannels = wf.getnchannels()
            sampwidth = wf.getsampwidth()
            framerate = wf.getframerate()
            nframes = wf.getnframes()
            comptype = wf.getcomptype()
            raw = wf.readframes(nframes)
    except wave.Error as exc:
        return [f"Invalid WAV header in {path}: {exc}"]

    duration_s = nframes / float(framerate) if framerate else 0.0
    if nchannels != CHANNELS:
        errors.append(f"{path.name}: expected {CHANNELS} channel, got {nchannels}")
    if sampwidth != SAMPLE_WIDTH:
        errors.append(f"{path.name}: expected {SAMPLE_WIDTH}-byte samples, got {sampwidth}")
    if framerate != SAMPLE_RATE:
        errors.append(f"{path.name}: expected {SAMPLE_RATE} Hz, got {framerate}")
    if comptype != "NONE":
        errors.append(f"{path.name}: expected PCM NONE compression, got {comptype}")
    if not (0.10 <= duration_s < MAX_DURATION_S):
        errors.append(f"{path.name}: duration {duration_s:.3f}s out of bounds [0.10, {MAX_DURATION_S})")

    if len(raw) == nframes * SAMPLE_WIDTH and nframes > 0:
        unpacked = struct.unpack(f"<{nframes}h", raw)
        peak = max(abs(x) for x in unpacked) / 32767.0
        if peak < 0.20 or peak > 0.95:
            errors.append(f"{path.name}: peak amplitude {peak:.3f} outside [0.20, 0.95]")
        if abs(unpacked[0]) > 32 or abs(unpacked[-1]) > 32:
            errors.append(f"{path.name}: non-zero boundary sample (possible click)")

    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate and validate Claysong UI chimes.")
    parser.add_argument(
        "--check",
        action="store_true",
        help="Verify on-disk WAV files match deterministic generator output and pass header checks.",
    )
    args = parser.parse_args()

    chimes = build_all_chimes()

    if not args.check:
        AUDIO_DIR.mkdir(parents=True, exist_ok=True)
        for path, data in chimes.items():
            path.write_bytes(data)

    errors: List[str] = []
    summaries: List[str] = []
    for path, expected in chimes.items():
        errs = validate_wav(path, expected)
        errors.extend(errs)
        if not errs:
            with wave.open(str(path), "rb") as wf:
                dur = wf.getnframes() / float(wf.getframerate())
            summaries.append(f"{path.name} ({dur:.2f}s, {len(expected)} B)")

    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    mode_label = "CHECK PASSED" if args.check else "GENERATED AND VERIFIED"
    print(f"{mode_label}: " + ", ".join(summaries))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
