"""Verify the hosted composer menus and Calendar dropdowns on private Windows desktops."""
import argparse
import json
import os
import time
from pathlib import Path

from PIL import Image

from mockshot import App, free_port


def repeat_row_fills(path):
    # Blank space to the right of Never, Daily and Weekly in the 1280x800 fixture.
    with Image.open(path) as image:
        return tuple(image.getpixel((1200, y)) for y in (430, 462, 494))


def run(exe, out, theme, rich):
    out = out.resolve()
    (out / "runtime").mkdir(parents=True, exist_ok=True)
    os.environ["MDMAIL_RICH_COMPOSE"] = "1" if rich else "0"
    body_line = 272 if rich else 234
    app = App(exe, out, free_port(8893), "menus-probe", "mockups", private_desktop=True)

    def send(command):
        answer = app.send(command)
        assert not answer.lower().startswith(("error", "no ", "unknown", "timeout", "usage")), (command, answer)
        return answer

    def state(command):
        return json.loads(send(command))

    def body():
        return state("composer state")["body"]

    def menu():
        return state("shell")["field_menu"]

    def shot(name, *, required=False):
        time.sleep(0.35)
        path = out / (name + ".png")
        command = f"screenshot {path}"
        for _ in range(2):
            answer = app.send(command)
            if answer.startswith("ok "):
                return path
            assert "no whole frame was drawn" in answer, (command, answer)
            send("caret-blink off")
        if required:
            raise AssertionError((command, answer))
        print(f"Screenshot unavailable for {name}: {answer}", flush=True)

    try:
        send("resize 1280 800")
        send("theme " + theme)
        assert state("shell")["dark"] == (theme == "dark")
        send("composer new Reader <reader@example.test>")
        send("composer editor " + ("rich" if rich else "plain"))
        send("composer set body We recieved the plan.")
        time.sleep(0.5)
        deadline = time.monotonic() + 8
        while True:
            send(f"rclick 350 {body_line}")
            assert menu()
            send("key i")
            if not menu():
                break
            send("key Escape")
            assert time.monotonic() < deadline, "Windows spelling did not flag the fixture"
            time.sleep(0.15)
        assert body() == "We recieved the plan."

        # Ignore removes the spelling rows for subsequent pointer openings.
        time.sleep(0.4)
        send(f"rclick 351 {body_line}")
        assert menu()
        send("key i")
        assert menu()
        send("key Escape")

        send("composer set body We recieved and wierd.")
        time.sleep(0.5)
        send("down 600 420")
        send(f"rclick 421 {body_line}")
        assert menu()
        # A held body press cannot select a row after the right press opens the menu.
        send(f"up 440 {body_line + 22}")
        assert menu() and body() == "We recieved and wierd."
        shot("spelling")
        send("key Home")
        send("key Enter")
        assert not menu()
        corrected = body()
        assert corrected != "We recieved and wierd." and corrected.startswith("We recieved and "), corrected
        send("key-repeat Enter")
        assert body() == corrected
        send("menukey")
        assert menu()
        shot("menu-key")
        send("key u")
        assert not menu() and body() == "We recieved and wierd."
        send("key-repeat u")
        assert body() == "We recieved and wierd."
        send("key Shift+F10")
        assert menu()
        send("key r")
        assert not menu() and body() == corrected
        send("key Shift+F10")
        send("key End")
        send("key Enter")
        send("type Selection replaced")
        assert body() == "Selection replaced"

        send("composer set body We saw wierd.")
        time.sleep(0.45)
        send(f"click 361 {body_line}")
        send("key Shift+F10")
        send("key i")
        assert menu(), "the keyboard opening included pointer-only spelling rows"
        send("key Escape")
        send(f"rclick 361 {body_line}")
        send("key a")
        if menu():
            send("key Enter")
        assert not menu() and body() == "We saw wierd."
        time.sleep(0.45)
        send(f"rclick 361 {body_line}")
        send("key i")
        assert menu(), "Add to dictionary did not suppress the spelling rows"
        send("key Escape")

        send("composer ai-menu")
        send("key End")
        send("key Right")
        shot("writing-submenu")
        send("key Enter")
        assert state("composer state")["writing"]
        send("key-repeat Enter")
        assert state("composer state")["writing"]
        send("key Escape")
        send("key Escape")
        if state("composer state")["open"]:
            send("key Escape")
        assert not state("composer state")["open"]

        send("palette")
        send("type go to cal")
        time.sleep(0.25)
        send("rclick 394 112")
        shot("palette-query-menu")
        send("key Escape")
        assert state("shell")["overlay"] == "palette"
        send("key Escape")
        assert state("shell")["overlay"] == ""

        send("cal open")
        send("cal new 2026-12-05T11:00 2026-12-05T12:00 Lane calendar")
        shot("calendar-editor")
        original = state("cal state")["editor_form"]["calendar"]
        send("key Tab")
        send("key Enter")
        send("key Down")
        shot("calendar-open")
        send("key Shift+Tab")
        send("key-repeat Shift+Tab")
        assert state("textbox")["text"] == "Lane calendar"
        assert state("cal state")["editor_form"]["calendar"] == original
        send("key Tab")
        send("key Enter")
        send("key Down")
        send("key Escape")
        send("key-repeat Escape")
        assert state("cal state")["editor_form"]["calendar"] == original
        send("key Enter")
        send("key Down")
        send("key Enter")
        assert state("cal state")["editor_form"]["calendar"] != original
        send("cal cancel")

        send("cal view week")
        send("cal demo large-import")
        start = state("cal dialog")["target"]
        shot("import-review")
        send("click 690 531")
        assert state("cal dialog")["destination_menu"]
        shot("import-destination")
        send("key Down")
        send("key Tab")
        send("key-repeat Tab")
        dialog = state("cal dialog")
        assert not dialog["destination_menu"] and dialog["target"] == start
        send("key Tab")
        send("key Enter")
        assert state("cal dialog")["destination_menu"]
        send("key Escape")
        send("key-repeat Escape")
        assert not state("cal dialog")["destination_menu"]
        send("key Escape")
        assert not state("cal state")["dialog_open"]

        send("cal subscribe")
        send("cal dialog name Team calendar")
        start = state("cal dialog")["interval"]
        time.sleep(0.35)
        send("key Tab")
        send("key Tab")
        send("key Enter")
        send("key Down")
        send("key Shift+Tab")
        send("key-repeat Shift+Tab")
        assert state("textbox")["text"] == "Team calendar"
        assert state("cal dialog")["interval"] == start
        send("key Tab")
        send("key Enter")
        send("key Down")
        send("key Enter")
        assert state("cal dialog")["interval"] != start
        send("key Escape")

        send("cal view tasks")
        send("cal select t2")
        panel = state("cal tp state")
        time.sleep(0.35)
        send("key Tab")
        send("key Tab")
        if panel["time"]:
            send("key Tab")
        send("key Tab")
        # The demo has one task list. Repeat has several options to navigate.
        send("key Tab")
        closed = repeat_row_fills(shot("task-dropdown-before", required=True))
        send("key Enter")
        opened = repeat_row_fills(shot("task-dropdown-open", required=True))
        highlight, background, third_row = opened
        assert highlight != background and background == third_row and opened != closed, (
            "Enter did not open Repeat with Never highlighted", closed, opened)
        send("key Down")
        moved = repeat_row_fills(shot("task-dropdown-highlight", required=True))
        assert moved == (background, highlight, background), (
            "Down did not move the Repeat highlight to Daily", opened, moved)
        send("key Escape")
        send("key-repeat Escape")
        dismissed = repeat_row_fills(shot("task-dropdown-dismissed", required=True))
        assert dismissed == closed, ("Escape did not dismiss Repeat", closed, dismissed)
        after = state("cal tp state")
        assert (after["id"], after["repeat"]) == (panel["id"], panel["repeat"])
    finally:
        verified = app.p.desktop_verified() and not app.foreground
        app.close()
        assert verified, "mdmail left the private desktop or took foreground focus"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--theme", choices=("dark", "light"), action="append")
    parser.add_argument("--editor", choices=("plain", "rich"), action="append")
    args = parser.parse_args()
    for theme in args.theme or ("dark", "light"):
        for editor in args.editor or ("plain", "rich"):
            variant = f"{theme}-{editor}"
            run(args.exe.resolve(), args.out / variant, theme, editor == "rich")
            print(f"{variant} composer, spelling, and Calendar dropdown probes passed")
