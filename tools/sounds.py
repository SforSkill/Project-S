"""Regenerates the recorded sounds of the client (assets/sounds/*.wav).

    python tools/sounds.py [--cache DIR]

Sources: OpenGameArt packs under CC0 1.0 (public domain, no attribution
required; listed anyway in assets/sounds/SOURCES.md). Recordings of real
firearms, steps and blasts; nothing taken from another game.

Each clip is cut from its source (one shot per clip: onsets are found on the
envelope), folded to mono, resampled to 44.1 kHz, peak-normalised to the level
of its sound and faded out, then written as 16-bit PCM. The client embeds them
(`crates/ps-client/src/audio.rs`, `RECORDED`); sounds without a recording stay
synthesised there.

Needs numpy and soundfile (`pip install numpy soundfile`) and 7-Zip (`7z`) for
the firearm library; downloads go to --cache (kept between runs, ~540 Mo).
"""

import argparse
import shutil
import subprocess
import urllib.parse
import urllib.request
import wave
from pathlib import Path

import numpy as np
import soundfile

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "sounds"
RATE = 44_100
DRIVE = 3.0  # soft-limiter gain (1 = none)
FILES = "https://opengameart.org/sites/default/files/"

# archive / file on OpenGameArt -> folder or file name in the cache
SOURCES = {
    "Prepared SFX Library.7z": "firearms",  # The Free Firearm Sound Library
    "Fantozzi-footsteps.7z": "footsteps",  # Fantozzi's Footsteps (Grass/Sand & Stone)
    "assaultriflereload1_0.wav": "rifle_reload.wav",  # Gun reload sounds
    "NenadSimic - Muffled Distant Explosion.wav": "explosion.wav",
    "melee sounds.zip": "melee",  # 3 melee sounds
}


def fetch(cache: Path) -> None:
    for remote, local in SOURCES.items():
        dest = cache / local
        if dest.exists():
            continue
        url = FILES + urllib.parse.quote(remote)
        req = urllib.request.Request(url, headers={"User-Agent": "project-s-sounds"})
        tmp = cache / ("dl-" + Path(remote).name)
        with urllib.request.urlopen(req, timeout=600) as r, open(tmp, "wb") as f:
            shutil.copyfileobj(r, f)
        if remote.endswith((".7z", ".zip")):
            seven = shutil.which("7z") or shutil.which("7za")
            if not seven:
                raise SystemExit("7-Zip (7z) is needed to extract " + remote)
            subprocess.run([seven, "x", "-y", f"-o{dest}", str(tmp)], check=True, capture_output=True)
            tmp.unlink()
        else:
            tmp.rename(dest)


def load(path: Path) -> np.ndarray:
    """Mono float samples at RATE."""
    data, rate = soundfile.read(str(path), dtype="float64", always_2d=True)
    mono = data.mean(axis=1)
    mono -= mono.mean()
    if rate != RATE:  # band-limited resampling through the spectrum
        n = round(len(mono) * RATE / rate)
        spec = np.fft.rfft(mono)
        keep = n // 2 + 1
        spec = spec[:keep] if len(spec) >= keep else np.pad(spec, (0, keep - len(spec)))
        mono = np.fft.irfft(spec, n) * n / len(data)
    return mono


def onsets(x: np.ndarray, gap: float = 0.25) -> list[int]:
    """Starts of the loud events (shots), at least `gap` s apart."""
    win = RATE // 1000
    env = np.abs(x[: len(x) // win * win]).reshape(-1, win).max(axis=1)
    loud = env > 0.3 * env.max()
    found, last = [], -(10**9)
    for i in np.flatnonzero(loud):  # a new event after `gap` s without loud sound
        if i - last > gap * 1000:
            found.append(int(i * win))
        last = i
    return found


def clip(x: np.ndarray, start: int, seconds: float, level: float, tail: float = 0.4) -> np.ndarray:
    """`seconds` from `start` (1 ms of pre-roll), peak at `level`, the last
    `tail` share faded out (cosine). A soft `tanh` limiter (DRIVE) lifts the
    body of the sound: a raw shot is a 1 ms spike that would sound thin next
    to the synthesised sounds."""
    a = max(start - RATE // 1000, 0)
    c = x[a : a + int(seconds * RATE)].copy()
    c = np.tanh(c / np.abs(c).max() * DRIVE) / np.tanh(DRIVE) * level
    fade = max(int(len(c) * tail), 1)
    c[-fade:] *= 0.5 * (1 + np.cos(np.linspace(0, np.pi, fade)))
    c[: RATE // 1000] *= np.linspace(0, 1, min(RATE // 1000, len(c)))
    c[0] = c[-1] = 0.0
    return c


def first_sound(x: np.ndarray, threshold: float = 0.05) -> int:
    return int(np.flatnonzero(np.abs(x) > threshold * np.abs(x).max())[0])


def shots(path: Path, count: int, seconds: float, level: float) -> list[np.ndarray]:
    """The `count` loudest single shots of a recording."""
    x = load(path)
    starts = onsets(x)
    peaks = [np.abs(x[s : s + RATE // 50]).max() for s in starts]
    best = sorted(range(len(starts)), key=lambda i: -peaks[i])[:count]
    out = []
    for i in sorted(best):
        nxt = starts[i + 1] if i + 1 < len(starts) else len(x)
        out.append(clip(x, starts[i], min(seconds, (nxt - starts[i]) / RATE), level))
    if len(out) < count:
        raise SystemExit(f"{path.name}: {len(out)} shots found, {count} wanted")
    return out


def single(path: Path, seconds: float, level: float, tail: float = 0.4) -> np.ndarray:
    x = load(path)
    return clip(x, first_sound(x), seconds, level, tail)


def layered(paths: list[Path], delay: float, seconds: float, level: float) -> np.ndarray:
    """Both feet landing: the steps stacked `delay` s apart."""
    n = int(seconds * RATE)
    mix = np.zeros(n)
    for k, p in enumerate(paths):
        x = load(p)
        x = x[first_sound(x) :][: n - int(k * delay * RATE)]
        at = int(k * delay * RATE)
        mix[at : at + len(x)] += x
    return clip(mix, 0, seconds, level)


def write(name: str, x: np.ndarray) -> None:
    path = OUT / f"{name}.wav"
    pcm = np.clip(np.round(x * 32767), -32768, 32767).astype("<i2")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(pcm.tobytes())
    print(f"{path.relative_to(ROOT)}  {len(x) / RATE:.2f} s")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cache", default=str(ROOT / "target" / "sound-sources"))
    cache = Path(ap.parse_args().cache)
    cache.mkdir(parents=True, exist_ok=True)
    fetch(cache)
    OUT.mkdir(parents=True, exist_ok=True)
    for old in OUT.glob("*.wav"):
        old.unlink()
    lib = cache / "firearms" / "Prepared SFX Library"
    steps = cache / "footsteps" / "Fantozzi-footsteps" / "flac"

    # Walther PPQ 9 mm, AK-47 7.62x39, Tikka T3 .30-06: near distance, front of shooter.
    for name, src, count, seconds, level in [
        ("shot_pistol", lib / "Walther PPQ" / "X_39P.wav", 3, 0.7, 0.9),
        ("shot_rifle", lib / "AK-47" / "C_28P.wav", 3, 0.6, 0.95),
        ("shot_sniper", lib / "Tikka" / "W_29P.wav", 2, 1.6, 1.0),
    ]:
        for i, x in enumerate(shots(src, count, seconds, level)):
            write(f"{name}_{i}", x)
    for i, f in enumerate(["StoneL1", "StoneR1", "StoneL2", "StoneR2"]):
        write(f"footstep_{i}", single(steps / f"Fantozzi-{f}.flac", 0.35, 0.45))
    for i, (a, b) in enumerate([("StoneL3", "StoneR3"), ("SandL3", "SandR3")]):
        write(f"land_{i}", layered([steps / f"Fantozzi-{a}.flac", steps / f"Fantozzi-{b}.flac"], 0.03, 0.45, 0.6))
    write("explosion_0", single(cache / "explosion.wav", 2.4, 1.0, 0.6))
    write("reload_0", single(cache / "rifle_reload.wav", 1.5, 0.6, 0.1))
    write("knife_0", single(cache / "melee" / "melee sounds" / "melee sound.wav", 0.45, 0.6))


if __name__ == "__main__":
    main()
