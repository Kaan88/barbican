"""Run the account-switch regressions on the unswitched private desktop."""
import json
import os
from pathlib import Path
import sys
import time

from mockshot import App


def run(exe, out, theme, port):
    out.mkdir(parents=True, exist_ok=True)
    app = App(exe, out, port, "switch-check", "mockups",
              login_fixture="settings-accounts.json", private_desktop=True)

    def send(command, expected=None):
        result = app.send(command)
        if expected is not None:
            assert expected in result, (command, result)
        else:
            assert not result.startswith(("error", "unknown", "usage", "timeout", "refused")), (command, result)
        return result

    def shell():
        return json.loads(send("shell"))

    try:
        send("resize 1280 800")
        send("theme " + theme)
        body = "The unsaved draft stays with the original account."
        send("composer new")
        send("composer set body " + body)
        start = shell()
        send("fixture-toast-account 1", "Send or close the message you are writing first.")
        assert json.loads(send("composer state"))["body"] == body
        assert shell()["active"] == start["active"]
        assert shell()["switching"] is None
        path = out / "runtime/app/mdmail/profiles/switch-check/accounts-data-v6/recovery/drafts.json"
        drafts = json.loads(path.read_text(encoding="utf-8"))["drafts"]
        assert any(d["account"] == start["accounts"][start["active"]]["loginId"] and d["text"] == body for d in drafts)
        send("composer discard")
        if json.loads(send("composer state"))["open"]:
            send("fask yes")
        assert not json.loads(send("composer state"))["open"]

        send("settings open")
        send("fixture-toast-account 1")
        assert shell()["switching"].startswith("Switching to ")
        send("settings set admin.key forbidden-fixture-edit", "Account change in progress.")
        assert shell()["active"] == start["active"]
        send("screenshot " + str(out / "switching-app.png"), "ok")
        send("switch-cancel")
        assert shell()["switching"] is None
        time.sleep(2.4)
        assert shell()["active"] == start["active"]

        send("fixture-toast-account 1")
        deadline = time.monotonic() + 8
        while shell()["switching"] is not None and time.monotonic() < deadline:
            time.sleep(0.1)
        state = shell()
        assert state["switching"] is None and state["active"] == 1, state
        assert state["background"] and not state["focused"]
    finally:
        app.close()
    assert not app.foreground, app.foreground
    print(f"{theme}: draft was written before notification switch, admin edit was blocked, Cancel preserved the login, and a new switch committed")


if __name__ == "__main__":
    exe, output, port = Path(sys.argv[1]), Path(sys.argv[2]), int(sys.argv[3])
    os.environ["MDMAIL_DEMO_SWITCH_DELAY_MS"] = "2300"
    for theme in ("light", "dark"):
        run(exe.resolve(), (output / f"switch-{theme}").resolve(), theme, port)
