"""Apply the published matrix-01 native-layout check to a1f81418's raw toggle scores."""

from collections import defaultdict
import json

import numpy as np

from webflash_score import TOLERANCE, delta, load, score_trial, timings


SIGNATURES = ("wrong_origin", "translated_tail", "blank")


def layout_check(before, settled, old_bounds, new_bounds):
    # The right-hand strip changes with Assistant placement and stays above both reader slots.
    bottom = min(272, old_bounds[1], new_bounds[1])
    strip = np.s_[88:bottom, 920:1278]
    old = before[strip]
    new = settled[strip]
    changed = delta(old, new) > TOLERANCE
    if not changed.any():
        raise ValueError("native Assistant strip has no layout change")

    def has_new_layout(frame):
        area = frame[strip]
        closer = delta(area, new) < delta(area, old)
        return 2 * np.count_nonzero(closer & changed) > np.count_nonzero(changed)

    return has_new_layout


def longest_episode(frames, stamps):
    start = previous = None
    longest = 0
    for frame in sorted(frames):
        if previous is None or frame != previous + 1:
            start = frame
        longest = max(longest, stamps[frame + 1] - stamps[start])
        previous = frame
    return longest


def score_toggles(root, *, write_scores=True):
    """Retain the raw diagnostics and write the matrix-filtered scores for every saved batch."""
    totals = defaultdict(lambda: {
        "captured": 0, "scored": 0, "invalid": 0,
        **{key: {"trials": 0, "worst_ms": 0.0} for key in (*SIGNATURES, "any")},
    })
    for path in sorted(root.glob("*/*/*/batch.json")):
        meta = json.loads(path.read_text(encoding="utf-8"))
        qpf = meta["qpf"]
        app, wgc = timings(path.parent, qpf)
        stamps = {index: stamp for stamp, index, _ in wgc}

        def frame(index):
            return load(path.parent / "wgc" / f"w{index:05}.png")

        rows = []
        for trial in meta["trials"]:
            group = totals[meta["theme"], trial["gesture"]]
            group["captured"] += 1
            try:
                # The historical scorer picks the last WGC before the gesture, the last WGC
                # inside its window, and the last app draw in that same window.
                raw = score_trial(path.parent, trial, app, wgc, qpf)
                qualifies = layout_check(
                    frame(raw["before_frame"]), frame(raw["settled_frame"]),
                    trial["before"], trial["after"],
                )
                flags = [flag for flag in raw["flags"] if qualifies(frame(flag["frame"]))]
            except (OSError, ValueError) as error:
                group["invalid"] += 1
                rows.append(dict(trial, error=str(error)))
                continue
            group["scored"] += 1
            rows.append(dict(raw, flags=flags, discarded_old_layout=[
                flag["frame"] for flag in raw["flags"] if flag not in flags
            ]))
            for key in (*SIGNATURES, "any"):
                indices = [flag["frame"] for flag in flags if key == "any" or key in flag]
                if indices:
                    result = group[key]
                    result["trials"] += 1
                    ms = 1000 * longest_episode(indices, stamps) / qpf
                    result["worst_ms"] = max(result["worst_ms"], ms)
        if write_scores:
            (path.parent / "matrix-scores.json").write_text(json.dumps(rows, indent=2), encoding="utf-8")
    return totals
