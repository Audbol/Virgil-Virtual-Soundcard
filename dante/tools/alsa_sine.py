"""Play or record the sine example's test signal through an ALSA device
(released Virgil's 'virgil' device), using libasound through ctypes, so no
ALSA tools need installing. tools/audio-bench.sh runs it.

  alsa_sine.py play DEVICE CHANNELS SECS
  alsa_sine.py record DEVICE CHANNELS SECS

Channel k (1-based) is a sine of period 47 + k samples at half scale,
24-bit in the top bits of an i32, exactly as crates/dante-net/examples/sine.rs
makes it. 'record' skips the first second, finds each channel's phase and
counts the samples that break it.
"""
import array
import ctypes
import math
import os
import sys

RATE = int(os.environ.get("RATE", "48000"))
S32_LE, RW_INTERLEAVED = 10, 3
asound = ctypes.CDLL("libasound.so.2")
asound.snd_strerror.restype = ctypes.c_char_p
asound.snd_pcm_readi.restype = ctypes.c_long
asound.snd_pcm_writei.restype = ctypes.c_long


def table(k):
    period = 47 + k
    out = []
    for i in range(period):
        v = math.sin(i / period * math.tau) * 0.5 * 8388607.0
        r = math.floor(v + 0.5) if v >= 0 else -math.floor(-v + 0.5)
        out.append(int(r) << 8)
    return out


def check(r, what):
    if r < 0:
        sys.exit(f"{what}: {asound.snd_strerror(r).decode()}")


def open_pcm(name, capture, channels):
    pcm = ctypes.c_void_p()
    check(asound.snd_pcm_open(ctypes.byref(pcm), name.encode(), 1 if capture else 0, 0), "open")
    check(asound.snd_pcm_set_params(pcm, S32_LE, RW_INTERLEAVED, channels, RATE, 1, 100000), "set_params")
    return pcm


def play(name, channels, secs):
    pcm = open_pcm(name, False, channels)
    n = 4800
    tiles = [table(k) * (1 + (n // (47 + k)) + 1) for k in range(1, channels + 1)]
    phase = [0] * channels
    buf = [0] * (n * channels)
    xruns = 0
    for _ in range(secs * RATE // n):
        for c in range(channels):
            period = 47 + c + 1
            buf[c::channels] = tiles[c][phase[c]:phase[c] + n]
            phase[c] = (phase[c] + n) % period
        data = array.array("i", buf).tobytes()
        r = asound.snd_pcm_writei(pcm, data, n)
        if r < 0:
            xruns += 1
            asound.snd_pcm_recover(pcm, int(r), 1)
    asound.snd_pcm_drain(pcm)
    print(f"played {secs} s on {channels} channels, {xruns} xruns")


def record(name, channels, secs):
    pcm = open_pcm(name, True, channels)
    n = 4800
    chunks = []
    xruns = 0
    frame_bytes = 4 * channels
    for _ in range((secs + 1) * RATE // n):
        buf = ctypes.create_string_buffer(n * frame_bytes)
        r = asound.snd_pcm_readi(pcm, buf, n)
        if r < 0:
            xruns += 1
            asound.snd_pcm_recover(pcm, int(r), 1)
            continue
        chunks.append(buf.raw[: r * frame_bytes])
    samples = array.array("i", b"".join(chunks)[RATE * frame_bytes:])
    frames = len(samples) // channels
    print(f"recorded {frames / RATE:.1f} s on {channels} channels, {xruns} xruns")
    bad_channels = 0
    for c in range(channels):
        got = list(samples[c::channels])
        t = table(c + 1)
        period = len(t)
        phase = next((p for p in range(period) if all(got[j] == t[(j + p) % period] for j in range(16))), None)
        if phase is None:
            silent = sum(1 for v in got if v == 0)
            print(f"  ch {c + 1:>2}: no phase found ({silent} of {len(got)} silent, first {got[:4]})")
            bad_channels += 1
            continue
        want = (t * (len(got) // period + 2))[phase:phase + len(got)]
        if got != want:
            wrong = sum(1 for a, b in zip(got, want) if a != b)
            print(f"  ch {c + 1:>2}: phase {phase}, {wrong} samples wrong")
            bad_channels += 1
        elif c < 4:
            print(f"  ch {c + 1:>2}: phase {phase}, every sample right")
    print(f"{channels - bad_channels} of {channels} channels exact")


if __name__ == "__main__":
    mode, name, channels, secs = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
    (play if mode == "play" else record)(name, channels, secs)
