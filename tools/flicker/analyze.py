"""analyze: finds flicker in a `flicker.py` recording, frame by frame.

For each case folder (OUT/<theme>/<case>/{app,wgc}) and each sequence (app: the bitmap the
window presented; wgc: what DWM composed, WebView2 children included):
  * a pixel EXCURSION is a run of 1..K frames whose value lies outside the range of the frame
    before the run and the frame after it by more than T (per channel): it went somewhere and came
    back. A fade, a slide or a hover change is monotonic and is not one; a one-frame flash of
    background, a layer missing for a frame, a still a frame early or late, an alpha stepping
    backwards are.
  * per frame: changed pixels vs the previous frame and their bounding box (`changes.csv`).
Flagged runs (at least MINPX pixels) go to `flags.csv` and `report.md`, each with its frames
(before | run... | after) cropped to the run's box (padded), and an amplified diff
(|run - before| x4) in `evidence/`.

  python tools/flicker/analyze.py OUT/<theme>/<case> [--t 40] [--k 3] [--minpx 30] [--seq app|wgc|both]
"""
import argparse, csv, json
from pathlib import Path

import numpy as np
from PIL import Image


def load(path):
    im = Image.open(path)
    a = np.asarray(im.convert("RGB"), dtype=np.int16)
    return a


def frames(d, prefix):
    fs = sorted(d.glob(f"{prefix}*.png"))
    return fs


def times(d, name):
    rows = list(csv.DictReader(open(d / name)))
    return rows


def crop(a, box, pad=24):
    x0, y0, x1, y1 = box
    h, w = a.shape[:2]
    x0, y0, x1, y1 = max(0, x0 - pad), max(0, y0 - pad), min(w, x1 + pad), min(h, y1 + pad)
    return a[y0:y1, x0:x1]


def strip(images, scale=1):
    hs = max(i.shape[0] for i in images)
    sep = np.full((hs, 4, 3), 255, np.uint8)
    parts = []
    for i in images:
        pad = np.zeros((hs, i.shape[1], 3), np.uint8)
        pad[: i.shape[0]] = np.clip(i, 0, 255).astype(np.uint8)
        parts += [pad, sep]
    im = Image.fromarray(np.concatenate(parts[:-1], axis=1))
    if scale != 1:
        im = im.resize((im.width * scale, im.height * scale), Image.NEAREST)
    return im


def analyze_seq(case, seq, files, ts, qpf, t0, T, K, MINPX, ev):
    n = len(files)
    if n < 3:
        return []
    imgs = {}

    def get(i):
        if i not in imgs:
            imgs[i] = load(files[i])
            for k in list(imgs):
                if k < i - K - 2:
                    del imgs[k]
        return imgs[i]

    ms = lambda i: (int(ts[i]["qpc"]) - t0) * 1000.0 / qpf
    flags = []
    changes = []
    shape0 = get(0).shape
    for i in range(1, n):
        a, b = get(i - 1), get(i)
        if a.shape != b.shape:
            changes.append((i, ms(i), -1, ""))
            continue
        d = np.abs(b - a).max(axis=2) > 8
        cnt = int(d.sum())
        box = ""
        if cnt:
            ys, xs = np.nonzero(d)
            box = f"{xs.min()} {ys.min()} {xs.max() + 1} {ys.max() + 1}"
        changes.append((i, round(ms(i), 2), cnt, box))
    # excursions: frames i..i+k-1 all outside [min(before, after) - T, max(before, after) + T]
    seen = np.zeros(shape0[:2], bool)
    for i in range(1, n - 1):
        before = get(i - 1)
        if before.shape != shape0:
            continue
        for k in range(1, K + 1):
            if i + k >= n:
                break
            after = get(i + k)
            if after.shape != shape0:
                break
            lo = np.minimum(before, after) - T
            hi = np.maximum(before, after) + T
            mask = None
            for j in range(i, i + k):
                f = get(j)
                if f.shape != shape0:
                    mask = None
                    break
                out = ((f < lo) | (f > hi)).any(axis=2)
                mask = out if mask is None else (mask & out)
            if mask is None:
                continue
            cnt = int(mask.sum())
            if cnt < MINPX:
                continue
            ys, xs = np.nonzero(mask)
            box = (int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1)
            run = [get(j) for j in range(i, i + k)]
            mag = int(max(np.abs(r - before).max(axis=2)[mask].max() for r in run))
            # what the run looks like in the middle of the box
            yc, xc = int(np.median(ys)), int(np.median(xs))
            flags.append({
                "seq": seq, "frame": i, "run": k, "ms": round(ms(i), 2),
                "dur_ms": round(ms(i + k) - ms(i), 2) if i + k < n else None,
                "px": cnt, "box": box, "mag": mag,
                "before_rgb": before[yc, xc].tolist(), "run_rgb": run[0][yc, xc].tolist(), "after_rgb": after[yc, xc].tolist(),
                "events": [e for e in ev if ms(i - 1) - 200 <= e[0] <= ms(i + k) + 5][-4:],
            })
    return flags, changes


def evidence(case_dir, seq, files, f, outdir, tag):
    i, k, box = f["frame"], f["run"], f["box"]
    seqs = [load(files[j]) for j in range(i - 1, min(len(files), i + k + 1))]
    crops = [crop(a, box) for a in seqs]
    before = crops[0]
    amp = [np.clip(np.abs(c - before) * 4, 0, 255) for c in crops[1:-1]]
    scale = 2 if max(c.shape[1] for c in crops) < 300 else 1
    name = f"{tag}-{seq}-f{i:05}"
    strip(crops, scale).save(outdir / f"{name}-seq.png")
    strip(amp, scale).save(outdir / f"{name}-diffx4.png")
    return name


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("case")
    ap.add_argument("--t", type=int, default=40)
    ap.add_argument("--k", type=int, default=3)
    ap.add_argument("--minpx", type=int, default=30)
    ap.add_argument("--seq", default="both")
    ap.add_argument("--max-evidence", type=int, default=12)
    a = ap.parse_args()
    d = Path(a.case)
    meta = json.loads((d / "meta.json").read_text())
    qpf = int(meta["qpf"])
    app_t = times(d / "app", "frames.csv")
    wgc_t = times(d / "wgc", "wgc.csv")
    t0s = [int(r["qpc"]) for r in app_t[:1] + wgc_t[:1]]
    t0 = min(t0s) if t0s else 0
    ev = []
    for r in csv.DictReader(open(d / "app" / "events.csv")):
        ev.append((round((int(r["qpc"]) - t0) * 1000.0 / qpf, 2), r["what"][:90]))
    out = d / "evidence"
    out.mkdir(exist_ok=True)
    allflags = []
    for seq in (["app", "wgc"] if a.seq == "both" else [a.seq]):
        files = frames(d / seq, "f" if seq == "app" else "w")
        ts = app_t if seq == "app" else wgc_t
        if len(files) != len(ts):
            n = min(len(files), len(ts))
            files, ts = files[:n], ts[:n]
        flags, changes = analyze_seq(d.name, seq, files, ts, qpf, t0, a.t, a.k, a.minpx, ev)
        with open(d / f"changes-{seq}.csv", "w", newline="") as fh:
            w = csv.writer(fh)
            w.writerow(["frame", "ms", "changed_px", "box"])
            w.writerows(changes)
        # one flag per (frame, run): the shortest run at a frame is the clearest
        best = {}
        for f in flags:
            best.setdefault(f["frame"], f)
        flags = sorted(best.values(), key=lambda f: f["frame"])
        for f in flags[: a.max_evidence]:
            f["evidence"] = evidence(d, seq, files, f, out, d.name)
        allflags += flags
    with open(d / "flags.json", "w") as fh:
        json.dump(allflags, fh, indent=1)
    lines = [f"# {d.name}", "", f"app frames {len(app_t)}, wgc frames {len(wgc_t)}; T={a.t} K={a.k} minpx={a.minpx}", ""]
    for f in allflags:
        lines.append(f"- {f['seq']} frame {f['frame']} (+{f['run']}) at {f['ms']} ms, {f['dur_ms']} ms long: {f['px']} px in {f['box']}, "
                     f"mag {f['mag']}; rgb {f['before_rgb']} -> {f['run_rgb']} -> {f['after_rgb']}; {f.get('evidence', '')}")
        for e in f["events"]:
            lines.append(f"    - {e[0]} ms {e[1]}")
    (d / "report.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("\n".join(lines[:80]))


if __name__ == "__main__":
    main()
