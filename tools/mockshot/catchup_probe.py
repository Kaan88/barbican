"""Probe the catch-up UI on unswitched private desktops using demo fixtures."""
import argparse
import json
import os
import re
from pathlib import Path
import time

from mockshot import App, free_port


def wait_for(read, check, timeout=8):
    deadline = time.monotonic() + timeout
    while True:
        value = read()
        if check(value):
            return value
        if time.monotonic() >= deadline:
            raise AssertionError(value)
        time.sleep(0.1)


def run(exe, out, theme):
    out.mkdir(parents=True, exist_ok=True)
    home = out / "fixture-home"
    projects = home / ".claude" / "projects"
    projects.mkdir(parents=True, exist_ok=True)
    projects_to_check = []
    for suffix in ("a", "b"):
        scratch_name = "mdmail-claude-" + suffix * 32
        cwd = out / "runtime" / "app" / scratch_name / "cwd"
        project = projects / re.sub(r"[^A-Za-z0-9]", "-", str(cwd))
        project.mkdir(exist_ok=True)
        if suffix == "a":
            (project / ".mdmail-owned-project").write_text(scratch_name, encoding="ascii")
        projects_to_check.append(project)

    original_home = os.environ.get("USERPROFILE")
    os.environ["USERPROFILE"] = str(home)
    try:
        app = App(exe, out, free_port(8893), "catchup-probe", "mockups", private_desktop=True)
    finally:
        if original_home is None:
            os.environ.pop("USERPROFILE", None)
        else:
            os.environ["USERPROFILE"] = original_home

    def send(command):
        answer = app.send(command)
        assert not answer.startswith(("error", "unknown", "usage", "timeout", "refused", "no ")), (command, answer)
        return answer

    def state(command):
        return json.loads(send(command))

    def shot(name):
        time.sleep(0.45)
        send(f"screenshot {out / (name + '.png')}")

    try:
        assert not projects_to_check[0].exists(), "named profile startup left an owned project"
        assert projects_to_check[1].is_dir(), "named profile startup removed an unmarked project"
        send("resize 1280 800")
        send(f"theme {theme}")
        send("open 0")
        send("ctx list")
        shot("conversation-menu")
        send("menu-pick Reply all")
        send("composer set body A reply from the conversation menu.")
        shot("reply-all")
        send("key Escape")
        if state("shell")["composer"] is not None:
            send("key Escape")

        send("assistant open")
        send("assistant send Delete the reviewed messages.")
        wait_for(lambda: state("assistant state"), lambda s: s["approval"])
        shot("delete-approval-top")
        send("wheel 1100 333 0 -300")
        wait_for(lambda: state("assistant state"), lambda s: s["details_scrolled"])
        shot("delete-approval-scrolled")
        send("open 1")
        wait_for(lambda: state("assistant state"), lambda s: not s["busy"])
        send("assistant send Delete the reviewed folder.")
        wait_for(lambda: state("assistant state"), lambda s: s["approval"])
        shot("folder-delete-approval")
        send("open 2")
        wait_for(lambda: state("assistant state"), lambda s: not s["approval"])

        send("cal open")
        send("cal view week")
        send("cal goto 2026-11-26")
        send("cal edit e-q3")
        send("cal title Unsaved shared title")
        send("cal notes Unsaved shared notes")
        send("cal save")
        assert state("cal state")["ask"]
        send("cal fixture-editor-grant revoke")
        send("cal save 2")
        calendar = state("cal state")
        assert calendar["editor"] and not calendar["ask"], calendar
        assert calendar["editor_form"]["grant_revoked"], calendar
        assert calendar["editor_form"]["title"] == "Unsaved shared title", calendar
        shot("calendar-grant-revoked")
        send("cal fixture-editor-grant restore")
        assert not state("cal state")["editor_form"]["grant_revoked"]
        send("cal cancel")
        send("cal today")
        send("cal view agenda")
        send("cal demo dense-feed")
        limited = state("cal state")
        assert limited["recurrence_limited"] and 0 < limited["occurrences"] <= 12000, limited
        shot("calendar-limited-feed")
        send("cal view month")
        send("cal demo dense-multiday")
        limited = state("cal state")
        assert limited["recurrence_limited"] and 0 < limited["occurrences"] < 4096, limited
        shot("calendar-limited-multiday-month")
        send("cal demo large-import")
        shot("calendar-import-preview-notice")
        send("cal dialog cancel")

        send("contacts open")
        send("contacts select 8")
        send("contacts edit")
        send("contacts set 1 Review")
        send("contacts save")
        assert 'detail=Some("Review Ito")' in send("contacts state")
        shot("contact-renamed")

        shell = state("shell")
        assert shell["background"] and not shell["focused"] and not app.foreground, shell
    finally:
        app.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    for theme in ("light", "dark"):
        run(args.exe.resolve(), args.out.resolve() / theme, theme)
        print(f"catch-up private-desktop probes passed in {theme}")
