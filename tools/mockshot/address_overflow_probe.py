"""Verify address overflow against the local Stalwart fixture.

Provide the test account via V35_FIXTURE_USER and V35_FIXTURE_PASSWORD. The probe
uses the fixture with two existing identities and cleans up its two temporary ones.
"""
import argparse
import base64
import json
import os
import time
from pathlib import Path
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
from urllib.parse import urlsplit
from uuid import uuid4

from mockshot import App, free_port

CORE = "urn:ietf:params:jmap:core"
MAIL = "urn:ietf:params:jmap:mail"
SUBMISSION = "urn:ietf:params:jmap:submission"
ORIGIN = "http://localhost:18090"


def is_fixture(url):
    endpoint = urlsplit(url)
    return endpoint.scheme == "http" and endpoint.hostname in ("127.0.0.1", "localhost") and endpoint.port == 18090


class FixtureRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if is_fixture(newurl):
            return super().redirect_request(req, fp, code, msg, headers, newurl)
        return None


def wait_for(read, predicate, timeout=18):
    deadline = time.monotonic() + timeout
    while True:
        value = read()
        if predicate(value):
            return value
        assert time.monotonic() < deadline, value
        time.sleep(0.15)


def run(exe, out, theme):
    out = out.resolve()
    (out / "runtime").mkdir(parents=True, exist_ok=True)
    user = os.environ["V35_FIXTURE_USER"]
    password = os.environ["V35_FIXTURE_PASSWORD"]
    auth = "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()
    opener = build_opener(ProxyHandler({}), FixtureRedirect())

    def fetch(url, payload=None):
        assert is_fixture(url), "expected the loopback fixture"
        data = None if payload is None else json.dumps(payload).encode()
        request = Request(url, data, {"Authorization": auth, "Content-Type": "application/json"})
        with opener.open(request, timeout=8) as response:
            return json.load(response)

    session = fetch(ORIGIN + "/.well-known/jmap")
    account = session["primaryAccounts"][MAIL]

    def identities(method, **values):
        [response] = fetch(session["apiUrl"], {
            "using": [CORE, MAIL, SUBMISSION],
            "methodCalls": [[f"Identity/{method}", {"accountId": account, **values}, "identities"]],
        })["methodResponses"]
        assert response[0] == f"Identity/{method}", response
        return response[1]

    suffix = uuid4().hex[:8]
    created = identities("set", create={
        "primary": {"name": f"Lane preferred {suffix}", "email": user},
        "remove": {"name": f"Lane removable {suffix}", "email": user},
    }).get("created") or {}
    app = None
    try:
        primary = created["primary"]["id"]
        removal = created["remove"]["id"]
        app = App(exe, out, free_port(8913), "address-probe", "0", private_desktop=True)

        def send(command):
            answer = app.send(command)
            assert not answer.lower().startswith(("error", "no ", "unknown", "timeout", "usage")), answer
            return answer

        def state(command):
            return json.loads(send(command))

        def shot(name):
            send(f"screenshot {out / (name + '.png')}")

        wait_for(lambda: state("shell"), lambda s: s["session"] == "sign-in")
        send("resize 1280 800")
        send("theme " + theme)
        time.sleep(0.25)
        send("click 600 367")
        send("type " + ORIGIN)
        send("click 600 306")
        send("type " + user)
        send("click 600 442")
        send("type " + password)
        send("click 480 485")
        send("click 640 530")
        wait_for(lambda: state("shell"), lambda s: s["session"] == "live")

        send("settings open")
        send("settings tab account")
        wait_for(lambda: send("settings rows"), lambda r: f"server.ident.edit:{removal}" in r)
        send("click 900 562")
        send("wheel 900 700 0 -440")
        time.sleep(0.5)
        shot("address-rows")
        primary_key = f"server.ident.edit:{primary}"
        removal_key = f"server.ident.edit:{removal}"
        send("click 1102 446")
        assert state("settings state")["popup"]
        time.sleep(0.35)
        shot("set-primary-menu")
        send("click 1000 486")
        wait_for(lambda: send("settings rows"), lambda r: r.split("server.ident.edit:", 1)[-1].startswith(primary + " "))
        send("click 1102 500")
        assert state("settings state")["popup"]
        time.sleep(0.35)
        send("click 1000 572")
        assert "choose Delete again" in state("settings state")["status"]
        assert removal in {i["id"] for i in identities("get")["list"]}
        send("click 1102 500")
        assert state("settings state")["popup"]
        time.sleep(0.35)
        shot("armed-delete-menu")
        send("click 1000 572")
        wait_for(lambda: send("settings rows"), lambda r: removal_key not in r)
        assert removal not in {i["id"] for i in identities("get")["list"]}
        print(f"{theme} primary and confirmed delete passed on loopback Stalwart")
    finally:
        try:
            if app is not None:
                verified = app.p.desktop_verified() and not app.foreground
                app.close()
                assert verified, "mdmail left the private desktop or took foreground focus"
        finally:
            remaining = {i["id"] for i in identities("get")["list"]}
            cleanup = [entry["id"] for entry in created.values() if entry["id"] in remaining]
            if cleanup:
                result = identities("set", destroy=cleanup)
                assert set(result.get("destroyed") or ()) == set(cleanup), result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    for theme in ("dark", "light"):
        run(args.exe.resolve(), args.out / theme, theme)
