"""Verify the Move picker on a private Windows desktop against disposable Stalwart."""
import argparse
import base64
import json
import os
import time
from pathlib import Path
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

from address_overflow_probe import CORE, MAIL, FixtureRedirect, fixture_origin, wait_for
from mockshot import App, free_port


def jmap_fixture(origin, user, password):
    redirect = FixtureRedirect(origin)
    opener = build_opener(ProxyHandler({}), redirect)
    auth = "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()

    def fetch(url, payload=None, content_type="application/json"):
        if not redirect.allows(url):
            raise ValueError("JMAP advertised a URL outside the fixture origin")
        headers = {"Authorization": auth, "Content-Type": content_type}
        with opener.open(Request(url, payload, headers), timeout=8) as response:
            return json.load(response)

    session = fetch(origin + "/.well-known/jmap")
    account = session["primaryAccounts"][MAIL]

    def call(method, **values):
        body = {"using": [CORE, MAIL], "methodCalls": [[method, {"accountId": account, **values}, "probe"]]}
        [response] = fetch(session["apiUrl"], json.dumps(body).encode())["methodResponses"]
        assert response[0] == method, response
        return response[1]

    def import_message(inbox, subject):
        raw = (f"From: {user}\r\nTo: {user}\r\nSubject: {subject}\r\n"
               f"Message-ID: <{uuid4().hex}@example.test>\r\nMIME-Version: 1.0\r\n"
               "Content-Type: text/plain; charset=UTF-8\r\n\r\nMove picker fixture.\r\n").encode()
        blob = fetch(session["uploadUrl"].replace("{accountId}", account), raw, "message/rfc822")["blobId"]
        result = call("Email/import", emails={"fixture": {"blobId": blob, "mailboxIds": {inbox: True}}})
        return result["created"]["fixture"]["id"]

    return call, import_message


def run(exe, out, theme, origin, user, password):
    out = out.resolve()
    (out / "runtime").mkdir(parents=True, exist_ok=True)
    os.environ.pop("MDMAIL_RICH_COMPOSE", None)
    jmap, import_message = jmap_fixture(origin, user, password)
    inbox = next(box["id"] for box in jmap("Mailbox/get")["list"] if box["role"] == "inbox")
    suffix = uuid4().hex[:8]
    folders = jmap("Mailbox/set", create={
        "first": {"name": f"Café A {suffix}"},
        "last": {"name": f"Café Z {suffix}"},
        "other": {"name": f"Other {suffix}"},
    })["created"]
    first, last, other = (folders[k]["id"] for k in ("first", "last", "other"))
    ids = []
    app = None

    try:
        ids.append(import_message(inbox, f"Move context {suffix}"))
        ids.append(import_message(inbox, f"Move reader {suffix}"))
        app = App(exe, out, free_port(8913), "move-picker-probe", "0", private_desktop=True)

        def send(command):
            answer = app.send(command)
            assert not answer.lower().startswith(("error", "no ", "unknown", "timeout", "usage")), (command.split()[0], answer)
            return answer

        def state(command="reader"):
            return json.loads(send(command))

        def picker():
            return state()["picker"]

        def memberships(message):
            return set(jmap("Email/get", ids=[message], properties=["id", "mailboxIds"])["list"][0]["mailboxIds"])

        def shot(name):
            path = out / (name + ".png")
            time.sleep(0.35)
            send(f"screenshot {path}")
            assert path.is_file(), path

        wait_for(lambda: state("shell"), lambda s: s["session"] == "sign-in")
        send("resize 1280 800")
        send("theme " + theme)
        time.sleep(0.25)
        send("click 600 367")
        send("type " + origin)
        send("click 600 306")
        send("type " + user)
        send("click 600 442")
        send("type " + password)
        send("click 480 485")
        send("click 640 530")
        shell = wait_for(lambda: state("shell"), lambda s: s["session"] == "live")
        assert shell["dark"] == (theme == "dark")
        wait_for(lambda: app.send(f"select {ids[0]}"), lambda s: s.startswith("ok"))
        send("key Shift+F10")
        send("key m")
        assert inbox not in picker()["rows"] and other in picker()["rows"], picker()
        send("type cafe")
        result = picker()
        assert result["rows"] == [first, last] and result["chosen"] == first, result
        assert result["names"] == [f"Café A {suffix}", f"Café Z {suffix}"], result
        shot("list-move-filter")
        send("menu-pick Tag")
        assert picker() is None
        send("menu-pick Move to")
        assert picker()["filter"] == "cafe" and picker()["rows"] == [first, last], picker()
        send("key End")
        assert picker()["chosen"] == last, picker()
        send("key Home")
        assert picker()["chosen"] == first, picker()
        send("key End")
        send("key Enter")
        send("key-repeat Enter")
        assert picker() is None
        wait_for(lambda: memberships(ids[0]), lambda boxes: boxes == {last})

        send(f"open {ids[1]}")
        wait_for(state, lambda s: s["shown"] == "ready" and s["subject"] == f"Move reader {suffix}")
        send("reader-tool more")
        send("menu-pick Move to")
        assert picker() and inbox not in picker()["rows"]
        send("key Escape")
        assert picker() is None and state()["menu"] is not None, (picker(), state()["menu"])
        send("key Escape")
        assert state()["menu"] is None
        send("click 995 63")
        assert picker() and inbox not in picker()["rows"]
        send("type Café")
        assert picker()["rows"] == [first, last], picker()
        shot("reader-move-filter")
        send("key Escape")
        assert picker()["filter"] == "" and other in picker()["rows"], picker()
        send("key-repeat Escape")
        assert picker() is not None
        send("key Escape")
        assert picker() is None and state()["menu"] is None
        assert memberships(ids[1]) == {inbox}

        send("reader-tool move")
        send("type cafe")
        send("key Tab")
        focus = state()["focus"]
        send("key-repeat Tab")
        assert picker() is None and state()["focus"] == focus
        send("reader-tool move")
        send("type cafe")
        send("key Home")
        send("key Enter")
        assert picker() is None
        wait_for(lambda: memberships(ids[1]), lambda boxes: boxes == {first})
        def sidebar_move(label):
            row = next(row for row in state("tree") if row["label"] == label)
            send(f"rclick {round(row['x'] + row['w'] / 2)} {round(row['y'] + row['h'] / 2)}")
            send("menu-pick Move to")
            assert other not in picker()["rows"], picker()

        def parent():
            return jmap("Mailbox/get", ids=[other], properties=["parentId"])["list"][0]["parentId"]

        sidebar_move(f"Other {suffix}")
        send("type cafe")
        send("key Home")
        send("key Enter")
        wait_for(parent, lambda value: value == first)
        wait_for(lambda: state("tree"), lambda rows: any(row["label"] == f"Other {suffix}" for row in rows))
        sidebar_move(f"Other {suffix}")
        send("type top level")
        send("key Enter")
        wait_for(parent, lambda value: value is None)
        print(f"{theme}: list, reader and sidebar Moves confirmed by JMAP, plus More, query restore, accents, Home/End, Escape and held keys", flush=True)
    finally:
        try:
            if app is not None:
                verified = app.p.desktop_verified() and not app.foreground
                app.close()
                assert verified, "mdmail left the private desktop or took foreground focus"
        finally:
            if ids:
                jmap("Email/set", destroy=ids)
            jmap("Mailbox/set", destroy=[other, first, last])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--server", required=True, help="disposable loopback Stalwart HTTP origin")
    args = parser.parse_args()
    origin = fixture_origin(args.server)
    for theme in ("light", "dark"):
        run(args.exe.resolve(), args.out / theme, theme, origin,
            os.environ["V35_FIXTURE_USER"], os.environ["V35_FIXTURE_PASSWORD"])
