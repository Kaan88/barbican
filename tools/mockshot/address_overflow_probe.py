"""Verify address overflow against the local Stalwart fixture.

Provide the test account via V35_FIXTURE_USER and V35_FIXTURE_PASSWORD. The probe
uses the fixture with two existing identities and cleans up its two temporary ones.
"""
import argparse
import base64
import json
import os
import socket
import time
from ipaddress import ip_address
from pathlib import Path
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
from urllib.parse import urlsplit
from uuid import uuid4

from PIL import Image

from mockshot import App, free_port

CORE = "urn:ietf:params:jmap:core"
MAIL = "urn:ietf:params:jmap:mail"
SUBMISSION = "urn:ietf:params:jmap:submission"


def fixture_origin(url):
    endpoint = urlsplit(url)
    if (endpoint.scheme != "http" or endpoint.hostname not in ("127.0.0.1", "localhost", "::1")
            or not endpoint.port or endpoint.port == 18090 or endpoint.username is not None
            or endpoint.path not in ("", "/") or endpoint.query or endpoint.fragment
            or any(c.isspace() or ord(c) < 32 for c in url)):
        raise ValueError("expected a disposable loopback HTTP origin on an explicit port other than 18090")
    addresses = socket.getaddrinfo(endpoint.hostname, endpoint.port, type=socket.SOCK_STREAM)
    if not addresses or any(not ip_address(address[4][0]).is_loopback for address in addresses):
        raise ValueError("the fixture server must resolve exclusively to loopback")
    return f"http://{endpoint.netloc.lower()}"


class FixtureRedirect(HTTPRedirectHandler):
    def __init__(self, origin):
        self.origin = origin

    def allows(self, url):
        endpoint = urlsplit(url)
        return (endpoint.scheme, endpoint.netloc.lower()) == ("http", urlsplit(self.origin).netloc)

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if self.allows(newurl):
            return super().redirect_request(req, fp, code, msg, headers, newurl)
        return None


def danger_ink(path, rect):
    with Image.open(path) as image:
        return sum(red > green + 40 and red > blue + 35
                   for red, green, blue in image.convert("RGB").crop(rect).getdata())


def wait_for(read, predicate, timeout=18):
    deadline = time.monotonic() + timeout
    while True:
        value = read()
        if predicate(value):
            return value
        assert time.monotonic() < deadline, value
        time.sleep(0.15)


def run(exe, out, theme, server):
    origin = fixture_origin(server)
    out = out.resolve()
    (out / "runtime").mkdir(parents=True, exist_ok=True)
    user = os.environ["V35_FIXTURE_USER"]
    password = os.environ["V35_FIXTURE_PASSWORD"]
    auth = "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()
    redirect = FixtureRedirect(origin)
    opener = build_opener(ProxyHandler({}), redirect)

    def fetch(url, payload=None):
        if not redirect.allows(url):
            raise RuntimeError("refusing a request outside the fixture origin")
        data = None if payload is None else json.dumps(payload).encode()
        request = Request(url, data, {"Authorization": auth, "Content-Type": "application/json"})
        with opener.open(request, timeout=8) as response:
            return json.load(response)

    session = fetch(origin + "/.well-known/jmap")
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
            path = out / (name + ".png")
            send(f"screenshot {path}")
            return path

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
        send(f"settings more {removal_key}")
        if not state("settings state")["popup"]:
            raise RuntimeError(f"failed to open overflow for {removal_key}")
        time.sleep(0.35)
        unarmed = shot("delete-menu")
        # The fixture's Delete row starts at x=978. Only the armed wording extends
        # into the second crop. Both captures come from opening this exact row ID.
        label_start = (978, 564, 1018, 581)
        label_suffix = (1021, 564, 1102, 581)
        if danger_ink(unarmed, label_start) < 20 or danger_ink(unarmed, label_suffix):
            raise RuntimeError(f"could not verify the unarmed Delete row for {removal_key}")
        send("click 1000 572")
        assert "choose Delete again" in state("settings state")["status"]
        assert removal in {i["id"] for i in identities("get")["list"]}
        send(f"settings more {removal_key}")
        time.sleep(0.35)
        armed = shot("armed-delete-menu")
        if (not state("settings state")["popup"] or danger_ink(armed, label_start) < 20
                or danger_ink(armed, label_suffix) < 40):
            raise RuntimeError(f"refusing confirmation: Delete is not visibly armed for {removal_key}")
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
    parser.add_argument("--server", required=True, help="disposable loopback Stalwart HTTP origin")
    args = parser.parse_args()
    try:
        origin = fixture_origin(args.server)
    except (ValueError, OSError) as error:
        parser.error(str(error))
    for theme in ("dark", "light"):
        run(args.exe.resolve(), args.out / theme, theme, origin)
