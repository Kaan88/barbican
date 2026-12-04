"""The message body's right-click menu with REAL trusted input (v32-bodyfix).

The demo's automation calls the page's own functions (`body at` -> `__bb.ctxAt`), which skip the
page's `contextmenu` listener; a mistake there (v29-bodymenu read `isTrusted` off Event.prototype,
where it has no getter, and threw) shipped unseen. This drives the page the way a user does:
WebView2 is started with remote debugging (WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS) and CDP's
Input.dispatchMouseEvent / Input.dispatchKeyEvent deliver trusted events in the renderer, with no
OS input and no focus taken. The app is mdmail's demo (MDMAIL_DEMO=mockups-html), started by
mockshot's App: a background window, a throwaway profile under OUTDIR.

Cases: the reader's HTML page (row 2), a conversation card's own page (row 8, card `-m104`);
in each a right-click on text, the Menu key and Shift+F10 (both reach the page's `contextmenu`
listener: CDP keys pass WebView2's accelerator hook), each checked on the app's `body` probe
(the menu open, of that page, keyboard or pointer as sent).
The card's links also go to the demo browser log with the main body collapsed or scrolled away.

Usage: python tools/cdp_bodymenu.py EXE OUTDIR [--port N] [--cdp N] [--expect-closed]
  --expect-closed: the run is of a build with the bug: every case must stay closed (proves the
  check catches it). Exit 1 when any case does not match.
"""
import argparse, json, os, sys, time, urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "mockshot"))
import mockshot  # noqa: E402
from websockets.sync.client import connect  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("exe")
ap.add_argument("out")
ap.add_argument("--port", type=int, default=8991, help="the app's automation port")
ap.add_argument("--cdp", type=int, default=9341, help="WebView2's remote debugging port")
ap.add_argument("--expect-closed", action="store_true")
a = ap.parse_args()
out = Path(a.out)
out.mkdir(parents=True, exist_ok=True)
results, bad = [], []


class Page:
    """One CDP connection to a WebView2 page (the reader's shell or a card's)."""

    def __init__(self, url):
        self.ws = connect(url, max_size=None)
        self.n = 0

    def req(self, method, **params):
        self.n += 1
        self.ws.send(json.dumps(dict(id=self.n, method=method, params=params)))
        while True:
            m = json.loads(self.ws.recv(timeout=20))
            if m.get("id") == self.n:
                if "error" in m:
                    raise ValueError(m)
                return m["result"]

    def js(self, expr):
        return self.req("Runtime.evaluate", expression=expr, returnByValue=True)["result"].get("value")

    def mouse(self, kind, x, y, button="none", buttons=0, clicks=0):
        self.req("Input.dispatchMouseEvent", type=kind, x=x, y=y, button=button, buttons=buttons, clickCount=clicks)

    def key(self, key, code, vk, modifiers=0):
        for kind in ("rawKeyDown", "keyUp"):
            self.req("Input.dispatchKeyEvent", type=kind, key=key, code=code, windowsVirtualKeyCode=vk, nativeVirtualKeyCode=vk, modifiers=modifiers)

    def close(self):
        self.ws.close()


def pages():
    """The WebView2 pages with a message shown (the shell's frame on screen), as (target, text)."""
    found = []
    for t in json.load(urllib.request.urlopen(f"http://127.0.0.1:{a.cdp}/json/list")):
        if t.get("type") not in ("page", "webview") or "webSocketDebuggerUrl" not in t:
            continue
        p = Page(t["webSocketDebuggerUrl"])
        try:
            text = p.js("(function(){try{var c=window.__bb&&window.__bb.cur&&window.__bb.cur();return c?c.contentDocument.body.innerText.slice(0,60):null}catch(e){return null}})()")
        finally:
            p.close()
        if text:
            found.append((t, text))
    return found


def record(case, ok, detail):
    results.append({"case": case, "ok": ok, "detail": detail})
    print(("PASS " if ok else "FAIL ") + case + "  " + json.dumps(detail)[:300], flush=True)
    if not ok:
        bad.append(case)


def run():
    os.environ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = f"--remote-debugging-port={a.cdp}"
    app = mockshot.App(Path(a.exe), out, a.port, "cdp-bodymenu", "mockups-html")
    s = app.send

    def j(cmd):
        for _ in range(10):
            r = s(cmd)
            try:
                return json.loads(r)
            except ValueError:
                time.sleep(0.4)
        return json.loads(s(cmd))

    def wait_menu(page_name, keyboard, secs=4.0):
        t0 = time.time()
        p = j("body")
        while time.time() - t0 < secs:
            p = j("body")
            if p["open"]:
                break
            time.sleep(0.1)
        hit = p.get("hit") or {}
        opened = bool(p["open"]) and p.get("page") == page_name and bool(hit.get("keyboard")) == keyboard
        return opened, {"open": p["open"], "page": p.get("page"), "keyboard": hit.get("keyboard"), "x": hit.get("x"), "y": hit.get("y"), "rows": [r["label"] for r in p["rows"]][:4]}

    def check(case, page, page_name, x, y):
        """Right-click, Menu key and Shift+F10 in one page."""
        expect = not a.expect_closed
        # a right-click on text, as the mouse does it (move, press, release with the right button)
        page.mouse("mouseMoved", x, y)
        page.mouse("mousePressed", x, y, "right", 2, 1)
        page.mouse("mouseReleased", x, y, "right", 0, 1)
        opened, d = wait_menu(page_name, False, 4.0 if expect else 2.0)
        record(f"{case}: right-click", opened == expect and (not opened or (abs(d["x"] - x) < 1 and abs(d["y"] - y) < 1)), d)
        s("key escape"); time.sleep(0.4)
        # the keyboard in the message: a left click puts it there first (as a user's click does)
        page.mouse("mousePressed", x, y, "left", 1, 1)
        page.mouse("mouseReleased", x, y, "left", 0, 1)
        time.sleep(0.3)
        page.key("ContextMenu", "ContextMenu", 93)
        opened, d = wait_menu(page_name, True, 4.0 if expect else 2.0)
        record(f"{case}: Menu key", opened == expect, d)
        s("key escape"); time.sleep(0.4)
        page.mouse("mousePressed", x, y, "left", 1, 1)
        page.mouse("mouseReleased", x, y, "left", 0, 1)
        time.sleep(0.3)
        page.key("F10", "F10", 121, modifiers=8)
        opened, d = wait_menu(page_name, True, 4.0 if expect else 2.0)
        # CDP's keys reach the renderer past WebView2's accelerator hook (where a real Shift+F10
        # goes to the app's `menuKey`), so Blink makes it the keyboard's `contextmenu` event, as
        # the Menu key: the page's listener is what is checked (the app's key path is `body key`)
        record(f"{case}: Shift+F10", opened == expect, d)
        s("key escape"); time.sleep(0.4)

    def check_card_link(case, page, cid, main_open):
        reader = j("reader")
        main = next(c for c in reader["conv"]["cards"] if c["main"])
        card_on_screen = any(c["id"] == cid and c["on_screen"] for c in j("body")["cards"])
        if not (reader["html"] and reader["web"]["slot"] is None and main["open"] == main_open and card_on_screen):
            record(case, False, {"html": reader["html"], "main_open": main["open"],
                                 "main_slot": reader["web"]["slot"], "card_on_screen": card_on_screen})
            return
        count = len(reader["links"])
        href = page.req("Runtime.evaluate", expression="""(() => {
            const link = window.__bb.cur().contentDocument.querySelector('a[href^="https:"]');
            link.click();
            return link.href;
        })()""", userGesture=True, returnByValue=True)["result"]["value"]
        for _ in range(25):
            links = j("reader")["links"][count:]
            if links:
                break
            time.sleep(0.1)
        record(case, links == ["browser " + href], links)

    try:
        s("sleep 1.5"); s("resize 1280 800"); s("theme light")
        # where isTrusted lives in this WebView2 (the reason for the bug): never on Event.prototype
        s("open 2")
        for _ in range(60):
            if pages():
                break
            time.sleep(0.25)
        found = pages()
        if not found:
            record("reader: the page is reachable over CDP", False, "no WebView2 page with a message")
            return
        t, text = found[0]
        page = Page(t["webSocketDebuggerUrl"])
        page.req("Emulation.setFocusEmulationEnabled", enabled=True)
        where = page.js("JSON.stringify({proto:!!Object.getOwnPropertyDescriptor(Event.prototype,'isTrusted'),own:!!Object.getOwnPropertyDescriptor(new Event('x'),'isTrusted')})")
        record("isTrusted is each event's own property, not Event.prototype's", json.loads(where) == {"proto": False, "own": True}, where)
        check("reader page", page, "reader", 30, 20)
        page.close()

        # a conversation card's own page
        fixture = out / "link-main-body.json"
        fixture.write_text(json.dumps({"subject": "Server move checklist",
                                      "htmlBody": [{"partId": "1", "type": "text/html"}],
                                      "bodyValues": {"1": {"value": "<p>Main message fixture.</p>" * 35}}}))
        s(f"reader-pref body-from {fixture.resolve()}")
        s("open 8"); time.sleep(2.0)
        ids = [c["id"] for c in j("reader")["conv"]["cards"]]
        cid = next(i for i in ids if i.endswith("-m104"))
        s(f"thread {ids.index(cid)}")
        last = None
        for _ in range(60):
            c = next((c for c in j("body")["cards"] if c["id"] == cid), None)
            if c and c["on_screen"] and c["slot"] == last and c["slot"][3] >= 200:
                break
            last = c and c["slot"]
            time.sleep(0.3)
        card_pages = [(t, tx) for t, tx in pages() if tx.startswith("Hi Robin")]
        if not card_pages:
            record("card page: reachable over CDP", False, "no card page with the digest")
            return
        page = Page(card_pages[0][0]["webSocketDebuggerUrl"])
        page.req("Emulation.setFocusEmulationEnabled", enabled=True)
        check("card page", page, f"card {cid}", 30, 12)
        if not a.expect_closed:
            main = next(i for i, c in enumerate(j("reader")["conv"]["cards"]) if c["main"])
            s(f"thread {main}"); time.sleep(0.6)
            check_card_link("card link: main collapsed", page, cid, False)
            s(f"thread {main}"); time.sleep(0.6)
            s("resize 1280 480"); time.sleep(0.5)
            card_top = next(c["screen"][0] for c in j("reader")["conv"]["cards"] if c["id"] == cid)
            s(f"wheel 1000 300 0 {round(265 - card_top)}"); time.sleep(0.5)
            check_card_link("card link: main scrolled out", page, cid, True)
        page.close()
        record("never came to the front", not app.foreground, app.foreground)
    finally:
        app.close()


run()
(out / "cdp-bodymenu.json").write_text(json.dumps(results, indent=1))
print("FAILS:", bad)
sys.exit(1 if bad else 0)
