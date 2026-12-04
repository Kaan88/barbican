"""Compare the released pin7 and its main baseline after visible capture is approved."""

import argparse
import csv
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

    def __init__(self, app, native_slots):
        self.app = app
        self.native_slots = native_slots
        self.hwnd = None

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


def capture_build(webflash, Run, resize, exe, root):
    def compare_theme(theme):
        folder = root / "wry" / "reveal" / theme
        folder.mkdir(parents=True)
        raw = webflash.mockshot.App(exe, folder, webflash.mockshot.free_port(8995),
                                    "pin7-flash", "mockups-html")
        app = RecordedApp(raw, resize.web_child_slots)
        wgc = None
        try:
            send = lambda command: webflash.send(app, command)
            send("resize 1280 800")
            app.hwnd = webflash.shown_window(raw, time.monotonic() + 5)
            # A disabled demo window still accepts TCP automation and excludes native input.
            webflash.u32.EnableWindow.argtypes = (wt.HWND, wt.BOOL)
            webflash.u32.IsWindowEnabled.argtypes = (wt.HWND,)
            webflash.u32.EnableWindow(app.hwnd, False)
            if webflash.u32.IsWindowEnabled(app.hwnd):
                raise RuntimeError("Could not disable native input on the demo window.")
            send(f"theme {theme}")
            send("open 2")
            webflash.wait_for_reader(app, time.monotonic() + 12)
            wgc = webflash.Wgc(app.hwnd)
            webflash.capture_theme(app, wgc, folder, "wry", "reveal", theme,
                                   PER_THEME, time.monotonic() + 95)

            resize_dir = root / theme / "web-assistant-00"
            resize_dir.mkdir(parents=True)
            # Use the original flash-254 trial timing and native rectangle format.
            run = Run.__new__(Run)
            run.out, run.hwnd, run.wgc, run.s = resize_dir, app.hwnd, wgc, send
            send("assistant open")
            webflash.wait_for_reader(app, time.monotonic() + 8, opened=True)

            def step(i):
                width = run.j("assistant state")["width"]
                x = round(1280 - width)
                resize.drag_step(run, x, x + (64 if i % 2 == 0 else -64), 420)

            resize.move_trials(run, "assistant-resize", resize.reader_move_state, step)
            files = sorted(resize_dir.glob("*/meta.json"))
            if (len(files) != PER_THEME or
                    any(json.loads(f.read_text())["wgc"] < 3 for f in files) or
                    webflash.u32.IsWindowEnabled(app.hwnd)):
                raise RuntimeError(f"Incomplete or unguarded resize trials: {resize_dir}")
        finally:
            try:
                if wgc is not None:
                    wgc.close()
            finally:
                raw.close()
        if raw.foreground:
            raise RuntimeError(f"Demo foreground detected: {raw.foreground}")
        (resize_dir / "complete").write_text("96 dpi; native input disabled; demo stayed inactive\n")

    for theme in THEMES:
        compare_theme(theme)
    webflash.score_run(root)


def print_scores(out, phases):
    for phase in phases:
        folder = out / phase
        with (folder / "summary.csv").open(newline="") as stream:
            rows = list(csv.DictReader(stream))
        if (len(rows) != 4 or
                any(int(r["scored"]) != PER_THEME or int(r["invalid"]) for r in rows)):
            raise RuntimeError(f"Incomplete toggle scores: {folder / 'summary.csv'}")
        opened = [r for r in rows if r["gesture"] == "open"]
        closed = [r for r in rows if r["gesture"] == "close"]
        resize = json.loads((folder / "exposed-strips.json").read_text())
        if len(resize) != 2 * PER_THEME:
            raise RuntimeError(f"Incomplete resize scores: {folder / 'exposed-strips.json'}")
        print(
            f"{phase} (each out of {2 * PER_THEME}): "
            f"OPEN wrong-origin {sum(int(r['wrong_origin']) for r in opened)}, "
            f"CLOSE translated {sum(int(r['translated_tail']) for r in closed)}, "
            f"blank open/close {sum(int(r['blank']) for r in opened)}/"
            f"{sum(int(r['blank']) for r in closed)}, "
            f"resize exposed-strip {sum(bool(r['flags']) for r in resize.values())}"
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path, help="unmodified release build of main 4ee30a7")
    parser.add_argument("candidate", type=Path, help="release build of v35-pin7")
    parser.add_argument("out", type=Path, help="new directory for recordings and score files")
    parser.add_argument("--foreground-approved", action="store_true")
    args = parser.parse_args()
    if not args.foreground_approved:
        parser.error("get the owner's approval for visible-desktop capture first")

    binaries = [args.baseline.resolve(strict=True), args.candidate.resolve(strict=True)]
    worktrees = Path(__file__).resolve().parents[3]
    webflash, Run, resize, scorer = load_tools(worktrees)
    webflash.u32.SetProcessDpiAwarenessContext.argtypes = (wt.HANDLE,)
    webflash.u32.SetProcessDpiAwarenessContext(wt.HANDLE(-4))
    for key in ("MDMAIL_WEBFLASH", "MDMAIL_WEBFLASH_ORDER", "MDMAIL_FLICKER_NO_PRIME",
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"):
        os.environ.pop(key, None)
    os.environ["FLICKER_TRIALS"] = str(PER_THEME)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    phases = ("main-4ee30a7", "pin7")
    for phase, exe in zip(phases, binaries):
        capture_build(webflash, Run, resize, exe, out / phase)
    subprocess.run([sys.executable, str(scorer), str(out), *phases], check=True)
    print_scores(out, phases)


if __name__ == "__main__":
    main()
