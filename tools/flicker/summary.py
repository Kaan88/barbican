"""summary: runs analyze.py on every case of a flicker.py output and tabulates the flags.

  python tools/flicker/summary.py OUT [--t 12] [--minpx 200] [--seq wgc]

Writes OUT/summary.md: per theme and case, the frames recorded and the flagged runs (app, wgc).
A flag is a candidate, not a verdict: a hover passing a row in one frame, a moving toast or a
selection's colour are excursions too. Open each case's report.md and evidence/ to judge.
"""
import argparse, json, subprocess, sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ap = argparse.ArgumentParser()
ap.add_argument("out")
ap.add_argument("--t", default="12")
ap.add_argument("--minpx", default="200")
ap.add_argument("--seq", default="both")
a = ap.parse_args()
out = Path(a.out)
rows = ["| theme | case | app frames | wgc frames | app flags | wgc flags |", "|---|---|---|---|---|---|"]
for meta in sorted(out.glob("*/*/meta.json")):
    d = meta.parent
    subprocess.run([sys.executable, str(HERE / "analyze.py"), str(d), "--t", a.t, "--minpx", a.minpx, "--seq", a.seq],
                   stdout=subprocess.DEVNULL, check=False)
    m = json.loads(meta.read_text())
    flags = json.loads((d / "flags.json").read_text()) if (d / "flags.json").exists() else []
    n = lambda s: sum(1 for f in flags if f["seq"] == s)
    rows.append(f"| {d.parent.name} | {d.name} | {m['app']} | {m['wgc']} | {n('app')} | {n('wgc')} |")
(out / "summary.md").write_text("\n".join(rows) + "\n", encoding="utf-8")
print("\n".join(rows))
