"""Exercise the cross-account editor and recovery guards on the private desktop."""
import json
from pathlib import Path
import sys

from mockshot import App


def run(exe, out, theme, port):
    out.mkdir(parents=True, exist_ok=True)
    app = App(exe, out, port, "crossacct-check", "mockups", private_desktop=True)

    def send(command, expected=None):
        result = app.send(command)
        assert not result.startswith(("error", "unknown", "usage", "timeout", "refused")), (command, result)
        if expected is not None:
            assert expected in result, (command, result)
        return result

    def shell():
        return json.loads(send("shell"))

    def ask_for(editor, destination):
        source = shell()["active"]
        send(f"fixture-toast-account {destination}")
        send("drag-state", f"SaveEditor({editor})")
        assert shell()["active"] == source and shell()["switching"] is None

    try:
        send("resize 1280 800")
        send("theme " + theme)

        send("contacts open")
        send("contacts select 8")
        send("contacts edit")
        send("contacts set 1 SavedOnFirstLogin")
        ask_for("Contact", 1)
        send("screenshot " + str(out / "contact-switch-app.png"), "ok")
        send("key Escape")
        assert shell()["active"] == 0
        ask_for("Contact", 1)
        send("key Tab")
        send("key Tab")
        send("key Enter")
        assert shell()["active"] == 1, shell()

        send("account 0")
        assert shell()["active"] == 0, shell()
        send("cal open")
        send("cal view week")
        send("cal goto 2026-11-26")
        send("cal edit e-q3")
        send("cal title StillOnlyInTheEditor")
        ask_for("Calendar", 1)
        send("screenshot " + str(out / "calendar-switch-app.png"), "ok")
        send("key Escape")
        send("cal state", "StillOnlyInTheEditor")
        ask_for("Calendar", 1)
        send("key Tab")
        send("key Tab")
        send("key Enter")
        assert json.loads(send("cal state"))["ask"] and shell()["active"] == 0
        send("key 3")
        assert shell()["active"] == 1, shell()

        send("account 0")
        send("cal open")
        send("cal view week")
        send("cal goto 2026-11-26")
        send("cal edit e-q3")
        send("cal title DiscardThisChange")
        ask_for("Calendar", 1)
        send("key Tab")
        send("key Enter")
        assert shell()["active"] == 1, shell()

        send("account 0")
        send("cal open")
        send("cal view week")
        send("cal goto 2026-11-26")
        send("cal edit e-q3")
        send("cal title ScopeNeedsAnAnswer")
        send("cal save")
        assert json.loads(send("cal state"))["ask"]
        send("fixture-toast-account 1")
        send("drag-state", "DiscardCalendarScope")
        send("screenshot " + str(out / "calendar-scope-switch-app.png"), "ok")
        send("key Escape")
        assert shell()["active"] == 0 and json.loads(send("cal state"))["ask"]
        send("fixture-toast-account 1")
        send("drag-state", "DiscardCalendarScope")
        send("key Right")
        send("key Enter")
        assert shell()["active"] == 1, shell()

        send("composer new")
        text = "Last keystrokes before the fixture push was rejected"
        send("composer set body " + text)
        before = shell()
        login = before["accounts"][before["active"]]["loginId"]
        send("fixture-push-rejected", "ok")
        after = shell()
        assert after["session"] == "sign-in" and after["composer"] is None, after
        assert after["background"] and not after["focused"] and not app.foreground, after
        drafts = out / "runtime/app/mdmail/profiles/crossacct-check/accounts-data-v6/recovery/drafts.json"
        saved = json.loads(drafts.read_text(encoding="utf-8"))["drafts"]
        assert any(d["account"] == login and d["text"] == text for d in saved), saved
        send("screenshot " + str(out / "push-rejected-app.png"), "ok")
        send("fixture-sign-in")
        assert shell()["active"] == 0, shell()
        send("contacts open")
        send("contacts select 8")
        send("contacts edit")
        send("contacts set 1 RestoredAfterSignIn")
        send("fixture-push-rejected")
        send("fixture-sign-in")
        send("contacts state", "editing=true")
        send("screenshot " + str(out / "contact-after-sign-in-app.png"), "ok")
        send("contacts save")
        send("contacts state", 'detail=Some("RestoredAfterSignIn Ito")')

        send("cal open")
        send("cal view week")
        send("cal goto 2026-11-26")
        send("cal edit e-q3")
        send("cal title CalendarRestoredAfterSignIn")
        send("cal save")
        assert json.loads(send("cal state"))["ask"]
        send("fixture-push-rejected")
        send("fixture-sign-in")
        state = json.loads(send("cal state", "CalendarRestoredAfterSignIn"))
        assert not state["ask"], state
        send("screenshot " + str(out / "calendar-after-sign-in-app.png"), "ok")
        send("cal cancel")

        send("account 1")
        send("cal open")
        send("cal new 2026-11-26T14:00:00 2026-11-26T15:00:00 OtherLogin")
        send("fixture-push-rejected")
        send("fixture-sign-in")
        assert shell()["active"] == 0 and "waiting in the original account" in shell()["status"], shell()
        assert "OtherLogin" not in send("cal open")
        send("account 1")
        send("cal state", "OtherLogin")
        print(f"{theme}: editor guards, calendar scope, and recovery after returning to the original login passed")
    finally:
        app.close()


if __name__ == "__main__":
    exe, output, port = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), int(sys.argv[3])
    for theme in ("light", "dark"):
        run(exe, output / f"interaction-{theme}", theme, port)
