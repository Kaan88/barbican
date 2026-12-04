"""Run the account-switch regressions on the unswitched private desktop."""
import json
import os
import socket
from pathlib import Path
import sys
import time

from mockshot import App


def handoff(out, app, url):
    file = out / f"runtime/app/mdmail/profiles/switch-check/instance-{app.port}.json"
    endpoint = json.loads(file.read_text(encoding="utf-8"))
    assert endpoint["pid"] == app.p.pid
    with socket.create_connection(("127.0.0.1", endpoint["port"]), timeout=4) as connection:
        with connection.makefile("rw", encoding="utf-8", newline="\n") as lane:
            assert lane.readline().strip() == endpoint["greet"]
            lane.write(f'{endpoint["token"]}\n{url}\n')
            lane.flush()
            assert lane.readline().strip() == "ok"


def wait_until(test, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if test():
            return
        time.sleep(0.1)
    raise AssertionError("fixture result did not arrive")


def run(exe, out, theme, port, fail=False):
    out.mkdir(parents=True, exist_ok=True)
    os.environ['MDMAIL_DEMO_FAIL_SWITCH_ACCOUNT'] = '1' if fail else ''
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
        if fail:
            wait_until(lambda: shell()["list_loaded"] > 0)
            start = shell()
            send("fixture-toast-account 1")
            assert shell()["switching"] is not None
            wait_until(lambda: shell()["switching"] is None)
            failed = shell()
            assert failed["status"].startswith("Couldn't open Robin (work): Mailbox/get failed"), failed
            for key in ("active", "folder", "list_loaded", "rows", "view"):
                assert failed[key] == start[key], (key, start[key], failed[key])
            send("screenshot " + str(out / "failed-switch-app.png"), "ok")
            assert failed["background"] and not failed["focused"]

            send("contacts open")
            send("fixture-toast-account 1")
            assert shell()["switching"] is not None
            send("tray new", "ok")
            pending = shell()
            assert pending["pending_launches"] == 1 and pending["active"] == start["active"], pending
            assert pending["view"] == "Contacts" and pending["composer"] is None, pending
            wait_until(lambda: shell()["switching"] is None and shell()["composer"] is not None)
            resumed = shell()
            assert resumed["active"] == start["active"] and resumed["pending_launches"] == 0, resumed
            assert resumed["view"] == "Mail" and resumed["composer"]["title"] == "New message", resumed
            time.sleep(0.5)
            send("screenshot " + str(out / "tray-on-failure-app.png"), "ok")
            print(f"{theme}: failed Mailbox/get preserved the outgoing view, then opened the queued tray draft on the original login")
            return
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

        send("fixture-contacts-reload")
        assert shell()["contacts_loading"]
        send("fixture-toast-account 1")
        wait_until(lambda: shell()["switching"] and not shell()["contacts_loading"])
        send("switch-cancel")
        assert shell()["view"] == "Contacts"
        assert "rows=0 " not in send("contacts state")

        send("fixture-toast-account 1")
        handoff(out, app, "mailto:recipient@example.test?subject=Queued%20on%20cancel")
        wait_until(lambda: shell()["pending_launches"] == 1)
        assert shell()["composer"] is None
        send("switch-cancel")
        wait_until(lambda: shell()["composer"] is not None)
        assert shell()["active"] == start["active"]
        assert shell()["composer"]["subject"] == "Queued on cancel"
        send("composer discard")
        if shell()["composer"] is not None:
            send("fask yes")

        send("fixture-toast-account 1")
        handoff(out, app, "mailto:recipient@example.test?subject=Queued%20on%20commit")
        wait_until(lambda: shell()["pending_launches"] == 1)
        assert shell()["composer"] is None
        wait_until(lambda: shell()["switching"] is None and shell()["composer"] is not None)
        state = shell()
        assert state["active"] == 1 and state["pending_launches"] == 0, state
        assert state["composer"]["subject"] == "Queued on commit"
        send("screenshot " + str(out / "queued-mailto-app.png"), "ok")
        assert state["background"] and not state["focused"]

        send("composer discard")
        if shell()["composer"] is not None:
            send("fask yes")
        send("contacts open")
        send("fixture-toast-account 0")
        assert shell()["switching"] is not None
        send("tray new", "ok")
        pending = shell()
        assert pending["pending_launches"] == 1 and pending["active"] == 1, pending
        assert pending["view"] == "Contacts" and pending["composer"] is None, pending
        wait_until(lambda: shell()["switching"] is None and shell()["composer"] is not None)
        switched = shell()
        assert switched["active"] == start["active"] and switched["pending_launches"] == 0, switched
        assert switched["view"] == "Mail" and switched["composer"]["title"] == "New message", switched
        time.sleep(0.5)
        send("screenshot " + str(out / "tray-on-success-app.png"), "ok")

        send("composer discard")
        assert shell()["composer"] is None
        send("menu rail")
        send("sleep 0.3")
        send("menu-pick Add account")
        assert shell()["session"] == "sign-in"
        send("close-to-tray on")
        send("window close")
        assert json.loads(send("desk"))["hidden"]
        handoff(out, app, "mailto:recipient@example.test?subject=Waiting%20for%20sign-in")
        wait_until(lambda: shell()["pending_launches"] == 1)
        send("tray open", "ok")
        assert not json.loads(send("desk"))["hidden"]
        assert shell()["session"] == "sign-in" and shell()["pending_launches"] == 1
        send("screenshot " + str(out / "tray-open-sign-in-app.png"), "ok")
        # Quit closes the fixture even with a mailto waiting for the sign-in.
        send_result = app.send("tray quit")
        assert send_result in ("ok", "timeout (connection closed)"), send_result
        wait_until(lambda: app.p.poll() is not None, timeout=4)
        assert app.p.poll() == 0
    finally:
        app.close()
        assert not app.foreground, app.foreground
    print(f"{theme}: recovery and switch regressions passed, and tray Open and Quit worked with a link waiting for sign-in")


if __name__ == "__main__":
    exe, output, port = Path(sys.argv[1]), Path(sys.argv[2]), int(sys.argv[3])
    os.environ["MDMAIL_DEMO_SWITCH_DELAY_MS"] = "2300"
    os.environ["MDMAIL_DEMO_LATENCY_MS"] = "600"
    for theme in ("light", "dark"):
        run(exe.resolve(), (output / f"switch-{theme}").resolve(), theme, port)
        run(exe.resolve(), (output / f"failed-switch-{theme}").resolve(), theme, port, fail=True)
