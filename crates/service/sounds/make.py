#!/usr/bin/env python3
"""Makes the sounds of the service: ./make.py (needs numpy). Short and soft, as they play in the middle of a game."""
import pathlib
import wave
import numpy as np

RATE = 48000


def note(hertz, start, length, total, loud=1.0):
    """One soft mallet: a tone with two quieter ones above it, which fade sooner"""
    t = np.arange(int(RATE * total)) / RATE - start
    fade = np.where(t < 0, 0, np.minimum(np.maximum(t, 0) / 0.004, 1) * np.exp(-np.maximum(t, 0) / length))
    return loud * sum(part * np.sin(2 * np.pi * hertz * by * t) * fade**by for by, part in ((1, 1), (2, 0.25), (3, 0.08)))


def write(name, sound):
    # No click at the end
    end = int(RATE * 0.02)
    sound[-end:] *= np.linspace(1, 0, end)
    sound = sound / np.abs(sound).max() * 0.35
    with wave.open(str(pathlib.Path(__file__).parent / f"{name}.wav"), "wb") as f:
        f.setparams((1, 2, RATE, 0, "NONE", None))
        f.writeframes((sound * 32767).astype("<i2").tobytes())


# Up for the start, down for the stop. The start is the shortest, as recording waits for it.
write("start", note(587.33, 0, 0.05, 0.24) + note(880, 0.08, 0.05, 0.24))
write("stop", note(880, 0, 0.06, 0.34) + note(587.33, 0.1, 0.07, 0.34))
write("saved", note(1046.5, 0, 0.05, 0.42, 0.7) + note(1318.5, 0.07, 0.05, 0.42, 0.8) + note(1568, 0.14, 0.08, 0.42))
