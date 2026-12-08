#!/usr/bin/env python3
"""Lineup videos: queue, workers, cache, validation, encoding, storage.

Renders with the real game client (`Project-S --capture-lineup`, real map,
textures, models, lighting) under Xvfb, then encodes with ffmpeg. Standard
library only.

    lineup_render.py enqueue --queue Q record.json [--cuts short,full]
    lineup_render.py work    --queue Q --store STORE [--workers 1] [--once]
    lineup_render.py render  record.json --store STORE [--cuts short]

Pipeline of one job (each step is checked; a failed job is retried up to
MAX_ATTEMPTS times with a growing delay, then moved to `failed/` with its
error):

 1. key  = sha256(record, client binary, game data fingerprint, cut, size,
           fps, pipeline version): a video already in the store under that
           key is reused (cache), never rendered twice;
 2. physics: `ps-lineup video-check` replays the throw in a full server
    simulation with real buttons; the video is refused if the trajectory
    differs (bit for bit);
 3. frames: `Project-S --capture-lineup` under `xvfb-run`, with a timeout;
 4. validation: frame count equals the plan's, every frame has the asked
    size, sampled frames are not uniform (black or blank render);
 5. encoding: MP4 (H.264), WebM (VP9), thumbnail, share card (1200 × 630);
 6. storage: `STORE/<key>/` with `manifest.json`; the job goes to `done/`.

Publishing is not done here: the website publishes a video only for a lineup
its owner chose to publish.

Never on a competitive game server: rendering is CPU heavy (software
rendering when there is no GPU). Workers run at the lowest priority
(`nice 19`) and wait while the machine's load is above `--max-load`.
"""

import argparse
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

PIPELINE_VERSION = 1
MAX_ATTEMPTS = 3
CUTS = ("short", "full")
ROOT = Path(__file__).resolve().parent.parent


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, file=sys.stderr, flush=True)


def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


class Tools:
    def __init__(self, args):
        self.client = Path(args.client or ROOT / "target/release/Project-S")
        if not self.client.exists():
            self.client = ROOT / "target/debug/Project-S"
        self.lineup = shutil.which("ps-lineup") or args.lineup_cli
        self.data = args.data
        self.size = args.size
        self.fps = args.fps
        self.timeout = args.timeout

    def fingerprint(self):
        cmd = [str(self.client), "--check"] + (["--data", self.data] if self.data else [])
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
        if out.returncode != 0:
            raise RuntimeError("client --check : " + out.stderr.strip()[-300:])
        return out.stdout.strip().split("empreinte")[-1].strip(" )")


def job_key(tools, record_bytes, cut):
    h = hashlib.sha256()
    for part in (
        record_bytes,
        sha256_file(tools.client).encode(),
        tools.fingerprint().encode(),
        cut.encode(),
        tools.size.encode(),
        str(tools.fps).encode(),
        str(PIPELINE_VERSION).encode(),
    ):
        h.update(hashlib.sha256(part).digest())
    return h.hexdigest()[:32]


def png_size(path):
    with open(path, "rb") as f:
        head = f.read(24)
    if head[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path} : pas une PNG")
    return struct.unpack(">II", head[16:24])


def gray_stddev(frame):
    """Standard deviation of a 64x36 grey version of a frame (0..255)."""
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", str(frame), "-vf", "scale=64:36,format=gray",
         "-f", "rawvideo", "-"],
        capture_output=True, check=True,
    ).stdout
    n = len(raw)
    mean = sum(raw) / n
    return (sum((b - mean) ** 2 for b in raw) / n) ** 0.5


def validate_frames(frames_dir, plan, size):
    frames = sorted(frames_dir.glob("frame-*.png"))
    want = len(plan["frames"])
    if len(frames) != want:
        raise RuntimeError(f"{len(frames)} images rendues, {want} attendues")
    w, h = (int(x) for x in size.split("x"))
    for f in frames:
        if png_size(f) != (w, h):
            raise RuntimeError(f"{f.name} : taille {png_size(f)} au lieu de {(w, h)}")
    step = max(1, len(frames) // 12)
    flat = [f.name for f in frames[::step] if gray_stddev(f) < 2.0]
    if flat:
        raise RuntimeError(f"images uniformes (rendu vide ?) : {', '.join(flat[:5])}")
    return len(frames)


def chapter_frame(plan, segment):
    for f_i, f in enumerate(plan["frames"]):
        if f["segment"] == segment:
            return f_i
    return 0


def encode(frames_dir, plan, out, fps):
    src = ["-framerate", str(fps), "-i", str(frames_dir / "frame-%05d.png")]
    ff = ["ffmpeg", "-v", "error", "-y"]
    subprocess.run(ff + src + ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20",
                               "-preset", "medium", "-movflags", "+faststart",
                               str(out / "video.mp4")], check=True)
    subprocess.run(ff + src + ["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "34",
                               "-row-mt", "1", "-deadline", "good", "-cpu-used", "4",
                               str(out / "video.webm")], check=True)
    # Thumbnail: the aim on the landmark (end of the aim chapter).
    aim = chapter_frame(plan, "throw") - 1
    thumb = frames_dir / f"frame-{max(aim, 0):05d}.png"
    subprocess.run(ff + ["-i", str(thumb), "-vf", "scale=480:-2", str(out / "thumb.jpg")],
                   check=True)
    # Share card: the result, 1200 x 630.
    res = chapter_frame(plan, "result") + 5
    res = min(res, len(plan["frames"]) - 1)
    card = frames_dir / f"frame-{res:05d}.png"
    subprocess.run(ff + ["-i", str(card), "-vf",
                         "scale=1200:630:force_original_aspect_ratio=increase,crop=1200:630",
                         str(out / "card.jpg")], check=True)
    shutil.copy(frames_dir / f"frame-{max(aim, 0):05d}.png", out / "capture-aim.png")
    shutil.copy(card, out / "capture-result.png")


def probe_duration(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration",
                          "-of", "csv=p=0", str(path)], capture_output=True, text=True)
    return float(out.stdout.strip() or 0)


def render_job(tools, record_path, cut, store):
    record_bytes = Path(record_path).read_bytes()
    record = json.loads(record_bytes)
    key = job_key(tools, record_bytes, cut)
    dest = Path(store) / key
    if (dest / "manifest.json").exists():
        log(f"{record['id']} {cut} : en cache ({key})")
        return json.loads((dest / "manifest.json").read_text()), True
    started = time.time()
    check = None
    if tools.lineup:
        out = subprocess.run(
            [tools.lineup, "video-check", "--record", str(record_path)]
            + (["--content", tools.data] if tools.data else []),
            capture_output=True, text=True, timeout=600)
        if out.returncode != 0:
            raise RuntimeError("video-check : " + out.stderr.strip()[-300:])
        check = json.loads(out.stdout)
        if not check.get("ok"):
            raise RuntimeError(f"trajectoire différente de la simulation : {check}")
    else:
        log("ps-lineup absent : vérification physique sautée (signalée dans le manifeste)")
    with tempfile.TemporaryDirectory(prefix="lineup-render-") as tmp:
        frames = Path(tmp) / "frames"
        cmd = ["xvfb-run", "-a", "-s", "-screen 0 1920x1080x24", "nice", "-n", "19",
               str(tools.client)]
        if tools.data:
            cmd += ["--data", tools.data]
        cmd += ["--capture-lineup", str(record_path), "--cut", cut, "--fps", str(tools.fps),
                "--size", tools.size, "--out", str(frames)]
        t0 = time.time()
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=tools.timeout)
        if out.returncode != 0:
            raise RuntimeError("rendu : " + (out.stderr or out.stdout).strip()[-400:])
        render_s = time.time() - t0
        plan = json.loads((frames / "plan.json").read_text())
        n = validate_frames(frames, plan, tools.size)
        staging = Path(store) / f".{key}.tmp"
        shutil.rmtree(staging, ignore_errors=True)
        staging.mkdir(parents=True)
        t1 = time.time()
        encode(frames, plan, staging, plan["fps"])
        shutil.copy(frames / "plan.json", staging / "plan.json")
        client_manifest = json.loads((frames / "manifest.json").read_text())
    manifest = {
        "key": key,
        "lineup": record["id"],
        "map": record["deps"]["map"],
        "cut": cut,
        "fps": plan["fps"],
        "size": tools.size,
        "frames": n,
        "duration_s": round(probe_duration(staging / "video.mp4"), 3),
        "chapters": plan["chapters"],
        "physics_check": check,
        "client_binary_sha256": sha256_file(tools.client),
        "data_fingerprint": client_manifest.get("data_fingerprint"),
        "client_version": client_manifest.get("client"),
        "pipeline_version": PIPELINE_VERSION,
        "render_seconds": round(render_s, 1),
        "encode_seconds": round(time.time() - t1, 1),
        "total_seconds": round(time.time() - started, 1),
        "files": {p.name: p.stat().st_size for p in sorted(staging.iterdir())},
        "created_unix": int(time.time()),
    }
    (staging / "manifest.json").write_text(json.dumps(manifest, indent=2))
    staging.rename(dest)
    log(f"{record['id']} {cut} : {n} images, {manifest['duration_s']} s de vidéo, "
        f"rendu {render_s:.0f} s -> {dest}")
    return manifest, False


def enqueue(args):
    q = Path(args.queue)
    for d in ("pending", "running", "done", "failed"):
        (q / d).mkdir(parents=True, exist_ok=True)
    rec = Path(args.record).resolve()
    data = json.loads(rec.read_text())
    for cut in args.cuts.split(","):
        if cut not in CUTS:
            sys.exit(f"coupe inconnue : {cut}")
        job = {"record": str(rec), "cut": cut, "attempts": 0, "errors": []}
        name = f"{data['id']}-{cut}.json"
        (q / "pending" / name).write_text(json.dumps(job, indent=2))
        print(q / "pending" / name)


def claim(q):
    for p in sorted((q / "pending").glob("*.json")):
        target = q / "running" / p.name
        try:
            os.rename(p, target)  # atomic: one worker wins
        except OSError:
            continue
        job = json.loads(target.read_text())
        if job.get("not_before", 0) > time.time():
            os.rename(target, p)
            continue
        return target, job
    return None, None


def worker(args, tools, idx):
    q = Path(args.queue)
    while True:
        while os.getloadavg()[0] > args.max_load:
            log(f"worker {idx} : charge {os.getloadavg()[0]:.1f} > {args.max_load}, attente")
            time.sleep(30)
        path, job = claim(q)
        if not path:
            if args.once:
                return
            time.sleep(5)
            continue
        job["attempts"] += 1
        try:
            manifest, cached = render_job(tools, job["record"], job["cut"], args.store)
            job["result"] = {"key": manifest["key"], "cached": cached}
            path.write_text(json.dumps(job, indent=2))
            os.rename(path, q / "done" / path.name)
        except Exception as e:  # noqa: BLE001 - every failure is recorded
            job["errors"].append(f"{time.strftime('%F %T')} : {e}")
            log(f"worker {idx} : échec {path.name} (essai {job['attempts']}) : {e}")
            if job["attempts"] >= MAX_ATTEMPTS:
                path.write_text(json.dumps(job, indent=2))
                os.rename(path, q / "failed" / path.name)
            else:
                job["not_before"] = time.time() + 60 * 2 ** job["attempts"]
                path.write_text(json.dumps(job, indent=2))
                os.rename(path, q / "pending" / path.name)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("enqueue", "work", "render"):
        p = sub.add_parser(name)
        p.add_argument("--client")
        p.add_argument("--lineup-cli")
        p.add_argument("--data")
        p.add_argument("--size", default="960x540")
        p.add_argument("--fps", type=int, default=24)
        p.add_argument("--timeout", type=int, default=4 * 3600)
        if name in ("enqueue", "render"):
            p.add_argument("record")
            p.add_argument("--cuts", default="short,full")
        if name in ("enqueue", "work"):
            p.add_argument("--queue", required=True)
        if name in ("work", "render"):
            p.add_argument("--store", required=True)
        if name == "work":
            p.add_argument("--workers", type=int, default=1)
            p.add_argument("--max-load", type=float, default=float(os.cpu_count() or 1))
            p.add_argument("--once", action="store_true")
    args = ap.parse_args()
    if args.cmd == "enqueue":
        return enqueue(args)
    tools = Tools(args)
    if args.cmd == "render":
        for cut in args.cuts.split(","):
            m, cached = render_job(tools, args.record, cut, args.store)
            print(json.dumps({"key": m["key"], "cached": cached, "duration_s": m["duration_s"]}))
        return
    import threading
    threads = [threading.Thread(target=worker, args=(args, tools, i)) for i in range(args.workers)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()


if __name__ == "__main__":
    main()
