"""Compare the released pin7 and its main baseline after visible capture is approved."""

import argparse
from contextlib import contextmanager
import ctypes
from ctypes import wintypes as wt
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import time


WEBFLASH_REV = "a1f81418384af557a29c859b4d3ae826e13813f2"
PER_THEME = 22
THEMES = ("light", "dark")
PHASES = ("main-4ee30a7", "pin7")


def load_tools(worktrees):
    branch = worktrees / "v35-webflash"
    subprocess.run(
        ["git", "-C", str(branch), "diff", "--exit-code", WEBFLASH_REV, "--",
         "tools/flicker", "tools/mockshot"],
        check=True,
    )
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(branch / "tools" / "flicker"))
    import webflash
    from flicker import Run

    archive = worktrees / "review" / "img" / "v33-pin4" / "round4"
    spec = importlib.util.spec_from_file_location("archive_flicker", archive / "flicker.py")
    resize = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(resize)
    return webflash, Run, resize, archive / "exposed_strips.py"


class RecordedApp:
    """Supply the native placement query on builds without the experiment's state command."""

    def __init__(self, app, native_slots, hwnd):
        self.app = app
        self.native_slots = native_slots
        self.hwnd = hwnd

    def send(self, command):
        if self.app.foreground:
            raise RuntimeError(f"Demo foreground detected: {self.app.foreground}")
        if command != "webflash state":
            return self.app.send(command)
        reader = json.loads(self.app.send("reader"))["web"]
        slots = self.native_slots(self.hwnd)
        if len(slots) > 1:
            raise RuntimeError(f"Expected a single demo reader: {slots}")
        return json.dumps({
            "place": reader["place"],
            "bounds": next(iter(slots.values()), None),
            "phase": None, "finished": None,
            "mode": "wry", "order": "reveal",
        })


def private_window(webflash, app, deadline):
    """Find the demo on its verified private desktop without changing the input desktop."""
    if not app.p.desktop_verified():
        raise RuntimeError("The demo is missing its private desktop.")
    u32 = webflash.u32
    window_callback = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    u32.EnumDesktopWindows.argtypes = (wt.HANDLE, window_callback, wt.LPARAM)
    u32.GetClientRect.argtypes = (wt.HWND, ctypes.POINTER(wt.RECT))
    u32.GetDpiForWindow.argtypes = (wt.HWND,)
    u32.GetDpiForWindow.restype = wt.UINT
    hwnd = None

    @window_callback
    def inspect(window, _):
        nonlocal hwnd
        pid = wt.DWORD()
        u32.GetWindowThreadProcessId(wt.HWND(window), ctypes.byref(pid))
        rect = wt.RECT()
        if (pid.value == app.p.pid and u32.GetClientRect(wt.HWND(window), ctypes.byref(rect))
                and (rect.right, rect.bottom) == webflash.SIZE):
            hwnd = window
            return False
        return True

    while time.monotonic() < deadline:
        u32.EnumDesktopWindows(app.p.desktop, inspect, 0)
        if hwnd:
            if u32.GetDpiForWindow(hwnd) != webflash.DPI:
                raise RuntimeError("The private demo must also be at 96 DPI.")
            return hwnd
        time.sleep(0.05)
    raise RuntimeError("The private demo did not reach 1280x800 client pixels.")


class NoCapture:
    """Run both app recording paths in private without starting WGC."""

    def start(self, _):
        pass

    def stop(self):
        return 0

    def close(self):
        pass


@contextmanager
def demo(webflash, resize, exe, folder, private):
    raw = webflash.mockshot.App(exe, folder, webflash.mockshot.free_port(8995),
                                "pin7-flash", "mockups-html", private_desktop=private)
    wgc = None
    try:
        webflash.send(raw, "resize 1280 800")
        deadline = time.monotonic() + 5
        hwnd = private_window(webflash, raw, deadline) if private else webflash.shown_window(raw, deadline)
        # The TCP test driver works while native input to the isolated demo is disabled.
        webflash.u32.EnableWindow.argtypes = (wt.HWND, wt.BOOL)
        webflash.u32.IsWindowEnabled.argtypes = (wt.HWND,)
        webflash.u32.EnableWindow(hwnd, False)
        if webflash.u32.IsWindowEnabled(hwnd):
            raise RuntimeError("Could not disable native input on the demo window.")
        app = RecordedApp(raw, resize.web_child_slots, hwnd)
        wgc = NoCapture() if private else webflash.Wgc(hwnd)
        yield app, wgc
        if webflash.u32.IsWindowEnabled(hwnd):
            raise RuntimeError("The native input guard was lost.")
    finally:
        try:
            if wgc is not None:
                wgc.close()
        finally:
            raw.close()
    if raw.foreground:
        raise RuntimeError(f"Demo foreground detected: {raw.foreground}")


def capture_build(webflash, Run, resize, exe, root, private):
    pairs = 1 if private else PER_THEME
    os.environ["FLICKER_TRIALS"] = str(pairs)
    for theme in THEMES:
        folder = root / "wry" / "reveal" / theme
        folder.mkdir(parents=True)
        # mockshot permits app frames only below this theme's output directory.
        staging = folder / "resize"
        staging.mkdir()
        with demo(webflash, resize, exe, folder, private) as (app, wgc):
            def send(command):
                return webflash.send(app, command)

            send(f"theme {theme}")
            send("open 2")
            webflash.wait_for_reader(app, time.monotonic() + 12)
            webflash.capture_theme(app, wgc, folder, "wry", "reveal", theme,
                                   pairs, time.monotonic() + 95)
            batch = json.loads((folder / "batch.json").read_text(encoding="utf-8"))
            if len(batch["trials"]) != 2 * pairs or not any((folder / "app").glob("f*.png")):
                raise RuntimeError(f"Incomplete toggle app capture: {folder}")

            run = Run.__new__(Run)
            run.out, run.hwnd, run.wgc, run.s = staging, app.hwnd, wgc, send
            send("assistant open")
            webflash.wait_for_reader(app, time.monotonic() + 8, opened=True)

            def step(i):
                width = run.j("assistant state")["width"]
                x = round(1280 - width)
                resize.drag_step(run, x, x + (64 if i % 2 == 0 else -64), 420)

            resize.move_trials(run, "assistant-resize", resize.reader_move_state, step)
            files = sorted(staging.glob("*/meta.json"))
            if (len(files) != pairs or
                    any(not any((f.parent / "app").glob("f*.png")) for f in files) or
                    (not private and any(json.loads(f.read_text())["wgc"] < 3 for f in files))):
                raise RuntimeError(f"Incomplete resize capture: {staging}")

        # Arrange the closed recordings for the historical flash-254 scorer.
        archive = root / theme / "web-assistant-00"
        archive.parent.mkdir()
        staging.rename(archive)
        if not private:
            (archive / "complete").write_text("96 dpi; native input disabled; demo stayed inactive\n")
        else:
            print(f"{root.name}/{theme}: private toggle and resize app frames verified", flush=True)


def format_result(flagged, scored, worst_ms):
    if not scored:
        return "Unmeasured"
    if not flagged:
        return f"0/{scored}"
    return f"{flagged}/{scored} · {worst_ms:.2f} ms"


def write_scores(out, scorer):
    from pin7_score import longest_episode, score_toggles

    recorded = [phase for phase in PHASES if (out / phase).is_dir()]
    subprocess.run([sys.executable, str(scorer), str(out), *recorded], check=True)
    lines = [
        "# Assistant flashes · Wry + Reveal", "",
        "Counts show flagged trials out of those scored, with the worst continuous episode.",
        "The matrix-01 native layout gate filters the toggle signatures.",
        "Resize durations use the flash-254 scorer's WGC callback clock.", "",
        "| Build | Gesture | Scored / planned | Wrong-origin | Translated | Blank | Resize stale strips | Any flag |",
        "|---|---|---:|---:|---:|---:|---:|---:|",
    ]
    planned = 2 * PER_THEME
    complete = True
    for phase in PHASES:
        root = out / phase
        scores = score_toggles(root)
        for gesture, signature in (("open", "wrong_origin"), ("close", "translated_tail")):
            groups = [scores[theme, gesture] for theme in THEMES]
            scored = sum(group["scored"] for group in groups)
            complete &= scored == planned and all(not group["invalid"] for group in groups)

            def result(key):
                return format_result(sum(g[key]["trials"] for g in groups), scored,
                                     max(g[key]["worst_ms"] for g in groups))

            wrong, translated = (result(signature), "—") if gesture == "open" else ("—", result(signature))
            lines.append(f"| {phase} | {gesture} | {scored}/{planned} | {wrong} | {translated} | "
                         f"{result('blank')} | — | {result('any')} |")
        strips_path = root / "exposed-strips.json"
        strips = json.loads(strips_path.read_text()) if strips_path.is_file() else {}
        worst = 0.0
        for trial in strips.values():
            durations = {flag["frame"]: flag["duration_ms"] for flag in trial["flags"]}
            # The legacy scorer supplies each flagged frame's time through the following frame.
            # Increment a synthetic clock only over those intervals; gaps break each episode.
            stamps = {}
            clock = 0.0
            for frame, elapsed in sorted(durations.items()):
                stamps[frame] = clock
                clock += elapsed
                stamps[frame + 1] = clock
            worst = max(worst, longest_episode(durations, stamps))
        scored = len(strips)
        complete &= scored == planned
        result = format_result(sum(bool(trial["flags"]) for trial in strips.values()), scored, worst)
        lines.append(f"| {phase} | resize | {scored}/{planned} | — | — | — | {result} | {result} |")

    summary = "\n".join(lines) + "\n"
    (out / "summary.md").write_text(summary, encoding="utf-8")
    print(summary, flush=True)
    return complete


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path, help="unmodified release build of main 4ee30a7")
    parser.add_argument("candidate", type=Path, help="release build of v35-pin7")
    parser.add_argument("out", type=Path, help="new directory for recordings and score files")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--foreground-approved", action="store_true",
                      help="the owner approved this visible-desktop capture")
    mode.add_argument("--private-dry-run", action="store_true",
                      help="one pair and resize per theme on private desktops, with app frames only")
    args = parser.parse_args()

    binaries = [args.baseline.resolve(strict=True), args.candidate.resolve(strict=True)]
    worktrees = Path(__file__).resolve().parents[3]
    webflash, Run, resize, scorer = load_tools(worktrees)
    webflash.u32.SetProcessDpiAwarenessContext.argtypes = (wt.HANDLE,)
    webflash.u32.SetProcessDpiAwarenessContext(wt.HANDLE(-4))
    for key in ("MDMAIL_WEBFLASH", "MDMAIL_WEBFLASH_ORDER", "MDMAIL_FLICKER_NO_PRIME",
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"):
        os.environ.pop(key, None)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    try:
        for phase, exe in zip(PHASES, binaries):
            capture_build(webflash, Run, resize, exe, out / phase, args.private_dry_run)
    except Exception as capture_error:
        if not args.private_dry_run:
            try:
                write_scores(out, scorer)
            except Exception as score_error:
                capture_error.add_note(f"Scoring saved captures also failed: {score_error}")
        raise
    if not args.private_dry_run and not write_scores(out, scorer):
        raise RuntimeError(f"Incomplete scores. See {out / 'summary.md'}")


if __name__ == "__main__":
    main()
