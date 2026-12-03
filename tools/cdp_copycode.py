"""Copy code, "Preview, then Copy", in the app with REAL trusted input (v32-copycode).

The demo (MDMAIL_DEMO=mockups-html, started by mockshot's App: a background window, a throwaway
profile under OUTDIR) shows a message's body read from MESSAGE_JSON (`reader-pref body-from`: a
real delivered mail, as `live_copy_code` leaves it with MDMAIL_LIVE_OUT). WebView2 runs with
remote debugging and CDP's Input.dispatchMouseEvent clicks the Copy code button drawn in the
shell (a trusted click, no OS input, no focus taken). Checked: the click opens the app's preview
(nothing is on the clipboard yet), the preview shows the hidden run and marks the invisible
character; Enter (the default, Copy) writes exactly the previewed text, read back from the
clipboard, which is put back afterwards. Screenshots of the reader and the dialog go to OUTDIR.

Usage: python tools/cdp_copycode.py EXE OUTDIR MESSAGE_JSON [--port N] [--cdp N] [--theme light|dark]
Exit 1 when any check fails.
"""
import argparse, ctypes, json, os, sys, time, urllib.request
from ctypes import wintypes
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "mockshot"))
import mockshot  # noqa: E402
from websockets.sync.client import connect  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("exe")
ap.add_argument("out")
ap.add_argument("message")
ap.add_argument("--port", type=int, default=8992, help="the app's automation port")
ap.add_argument("--cdp", type=int, default=9342, help="WebView2's remote debugging port")
ap.add_argument("--theme", default="light")
a = ap.parse_args()
out = Path(a.out).resolve()
out.mkdir(parents=True, exist_ok=True)
results, bad = [], []

u32, k32 = ctypes.windll.user32, ctypes.windll.kernel32
u32.GetClipboardData.restype = ctypes.c_void_p
u32.SetClipboardData.restype = ctypes.c_void_p
u32.SetClipboardData.argtypes = [wintypes.UINT, ctypes.c_void_p]
k32.GlobalLock.restype = ctypes.c_void_p
k32.GlobalLock.argtypes = [ctypes.c_void_p]
k32.GlobalUnlock.argtypes = [ctypes.c_void_p]
k32.GlobalAlloc.restype = ctypes.c_void_p
k32.GlobalSize.restype = ctypes.c_size_t
k32.GlobalSize.argtypes = [ctypes.c_void_p]


def clip_get():
    for _ in range(20):
        if u32.OpenClipboard(None):
            break
        time.sleep(0.05)
    else:
        return None
    try:
        h = u32.GetClipboardData(13)
        if not h:
            return None
        p = k32.GlobalLock(h)
        try:
            raw = ctypes.string_at(p, k32.GlobalSize(h))
        finally:
            k32.GlobalUnlock(h)
        t = raw.decode("utf-16-le", "surrogatepass")
        return t.split("\0", 1)[0]
    finally:
        u32.CloseClipboard()


def clip_set(text):
    data = (text + "\0").encode("utf-16-le", "surrogatepass")
    for _ in range(20):
        if u32.OpenClipboard(None):
            break
        time.sleep(0.05)
    else:
        return False
    try:
        u32.EmptyClipboard()
        h = k32.GlobalAlloc(2, len(data))
        p = k32.GlobalLock(h)
        ctypes.memmove(p, data, len(data))
        k32.GlobalUnlock(h)
        return bool(u32.SetClipboardData(13, h))
    finally:
        u32.CloseClipboard()


class Page:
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

    def close(self):
        self.ws.close()


def record(case, ok, detail):
    results.append({"case": case, "ok": ok, "detail": detail})
    print(("PASS " if ok else "FAIL ") + case + "  " + json.dumps(detail, ensure_ascii=True)[:400], flush=True)
    if not ok:
        bad.append(case)


def shell_page():
    for t in json.load(urllib.request.urlopen(f"http://127.0.0.1:{a.cdp}/json/list")):
        if t.get("type") not in ("page", "webview") or "webSocketDebuggerUrl" not in t:
            continue
        p = Page(t["webSocketDebuggerUrl"])
        n = p.js("(function(){try{return window.__bb?window.__bb.codes().length:0}catch(e){return 0}})()")
        if n:
            return p
        p.close()
    return None


def run():
    os.environ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = f"--remote-debugging-port={a.cdp}"
    app = mockshot.App(Path(a.exe), out, a.port, "cdp-copycode", "mockups-html")
    s = app.send

    def j(cmd):
        for _ in range(10):
            r = s(cmd)
            try:
                return json.loads(r)
            except ValueError:
                time.sleep(0.4)
        return json.loads(s(cmd))

    saved = clip_get()
    try:
        s("sleep 1.5"); s("resize 1280 800"); s(f"theme {a.theme}")
        r = s(f"reader-pref body-from {Path(a.message).resolve()}")
        record("the delivered body is loaded into the demo", r == "ok", r)
        s("open 0")
        page = None
        for _ in range(60):
            page = shell_page()
            if page:
                break
            time.sleep(0.25)
        if not page:
            record("the reader's page has a Copy code button", False, "none over CDP")
            return
        page.req("Emulation.setFocusEmulationEnabled", enabled=True)
        time.sleep(0.6)
        s(f"screenshot {out / ('reader-' + a.theme + '.png')}")
        b = page.js("JSON.stringify(__bb.codes()[0])")
        b = json.loads(b)
        record("the button is drawn and accepted", b["shown"] and b["ok"], {k: b[k] for k in ("x", "y", "w", "h")})
        clip_set("mdmail cdp_copycode: nothing copied yet")
        x, y = b["x"] + b["w"] / 2, b["y"] + b["h"] / 2
        page.mouse("mouseMoved", x, y)
        page.mouse("mousePressed", x, y, "left", 1, 1)
        page.mouse("mouseReleased", x, y, "left", 0, 1)
        code = None
        for _ in range(40):
            code = j("reader").get("code")
            if code:
                break
            time.sleep(0.1)
        record("a trusted click opens the preview", bool(code), code and code["summary"])
        if not code:
            return
        record("the click itself copied nothing", clip_get() == "mdmail cdp_copycode: nothing copied yet", clip_get())
        rows = code["rows"]
        record("the hidden run shows in the preview", any("evil.example" in r for r in rows), rows)
        record("the zero-width space is marked", any("‹U+200B›" in r for r in rows), rows)
        record("the tab is marked", any(r.startswith("→") for r in rows), rows)
        record("the warning says what is hidden", bool(code["warning"]), code["warning"])
        time.sleep(0.5)
        s(f"screenshot {out / ('dialog-' + a.theme + '.png')}")
        time.sleep(max(600, u32.GetDoubleClickTime() + 150) / 1000 + 0.05)
        s("key Tab")
        time.sleep(0.2)  # wait for focus to be painted on Copy
        r = s("key enter")
        time.sleep(0.4)
        got = clip_get()
        after = j("reader")
        record("Enter copies exactly the previewed text", got == code["text"], {"clipboard": got, "previewed": code["text"]})
        record("the dialog closed with a line-count toast", after.get("code") is None and after["status"].startswith("Copied "), after["status"])
        page.close()
        record("never came to the front", not app.foreground, app.foreground)
    finally:
        if saved is not None:
            clip_set(saved)
        app.close()


run()
(out / "cdp-copycode.json").write_text(json.dumps(results, indent=1, ensure_ascii=True))
print("FAILS:", bad)
sys.exit(1 if bad else 0)
