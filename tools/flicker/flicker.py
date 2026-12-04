"""flicker: frame-by-frame capture of mdmail's animations and transitions (v32-flicker).

Two recordings of the same moments, on one clock (QueryPerformanceCounter):
  * in-app (`rec start DIR` on the automation channel, `src/ui/framerec.rs`): every frame the
    window draws, the whole bitmap as presented, with its damage -> OUT/<case>/app/f00000.png,
    frames.csv, events.csv (the commands and input events);
  * outside (Windows Graphics Capture of the window, `windows-capture`): every frame DWM composes
    for the window, with the WebView2 children and the compositor's own doing -> OUT/<case>/wgc/
    w00000.png, wgc.csv.
Then `analyze.py` diffs consecutive frames and flags the ones where pixels go somewhere and back.

The app is mdmail's demo (MDMAIL_DEMO=mockups or mockups-html) in automation mode, started by
mockshot's App: a background window that never takes the focus, a throwaway profile under OUT.
Pages are driven over CDP (WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS) for real right-clicks in them.

  python tools/flicker/flicker.py EXE OUT [case ...]      (no case: all of them)
  python tools/flicker/flicker.py --list

Needs Python 3.11+, numpy, opencv-python, Pillow, websockets, windows-capture.
"""
import argparse, csv, ctypes, ctypes.wintypes as wt, json, os, sys, threading, time, urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "mockshot"))
import mockshot  # noqa: E402

k32 = ctypes.windll.kernel32
u32 = ctypes.windll.user32


def qpc():
    c = ctypes.c_int64()
    k32.QueryPerformanceCounter(ctypes.byref(c))
    return c.value


def qpf():
    c = ctypes.c_int64()
    k32.QueryPerformanceFrequency(ctypes.byref(c))
    return c.value


def window_of(pid):
    """The app's main window: the largest visible top-level window of `pid`."""
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def cb(h, _):
        p = wt.DWORD()
        u32.GetWindowThreadProcessId(h, ctypes.byref(p))
        if p.value == pid and u32.IsWindowVisible(h):
            r = wt.RECT()
            u32.GetWindowRect(h, ctypes.byref(r))
            found.append(((r.right - r.left) * (r.bottom - r.top), h))
        return True
    u32.EnumWindows(cb, 0)
    return max(found)[1] if found else None


class Wgc:
    """Windows Graphics Capture of one window: every composed frame while `on`, as PNGs."""

    def __init__(self, hwnd):
        from windows_capture import WindowsCapture
        self.on = False
        self.dir = None
        self.rows = []
        self.pool = ThreadPoolExecutor(6)
        self.n = 0
        self.lock = threading.Lock()
        cap = WindowsCapture(cursor_capture=False, draw_border=False, window_hwnd=hwnd, minimum_update_interval=1, dirty_region=False)

        @cap.event
        def on_frame_arrived(frame, control):
            if not self.on:
                return
            t = qpc()
            buf = frame.frame_buffer.copy()
            with self.lock:
                i = self.n
                self.n += 1
                self.rows.append((i, t, frame.timespan, frame.width, frame.height))
                d = self.dir
            self.pool.submit(_write, d / f"w{i:05}.png", buf)

        @cap.event
        def on_closed():
            pass
        self.ctl = cap.start_free_threaded()

    def start(self, d):
        d.mkdir(parents=True, exist_ok=True)
        with self.lock:
            self.dir, self.rows, self.n = d, [], 0
        self.on = True

    def stop(self):
        self.on = False
        time.sleep(0.05)
        self.pool.shutdown(wait=True)
        self.pool = ThreadPoolExecutor(6)
        with open(self.dir / "wgc.csv", "w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["idx", "qpc", "timespan", "w", "h"])
            w.writerows(self.rows)
        return len(self.rows)

    def close(self):
        try:
            self.ctl.stop()
        except Exception:
            pass


def _write(path, buf):
    import cv2
    cv2.imwrite(str(path), buf, [cv2.IMWRITE_PNG_COMPRESSION, 1])


class Page:
    """One CDP connection to a WebView2 page (cdp_bodymenu.py's)."""

    def __init__(self, url):
        from websockets.sync.client import connect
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

    def rclick(self, x, y):
        self.mouse("mouseMoved", x, y)
        self.mouse("mousePressed", x, y, "right", 2, 1)
        self.mouse("mouseReleased", x, y, "right", 0, 1)

    def close(self):
        self.ws.close()


class Run:
    def __init__(self, exe, out, port, cdp, demo, theme):
        self.out = out
        os.environ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = f"--remote-debugging-port={cdp}"
        self.cdp = cdp
        self.app = mockshot.App(Path(exe), out, port, "flicker", demo)
        self.s = self.app.send
        self.s("sleep 1.5")
        self.s("resize 1280 800")
        self.s(f"theme {theme}")
        self.s("sleep 0.6")
        hwnd = None
        for _ in range(50):
            hwnd = window_of(self.app.p.pid)
            if hwnd:
                break
            time.sleep(0.1)
        self.hwnd = hwnd
        self.wgc = Wgc(hwnd)
        time.sleep(0.3)

    def j(self, cmd):
        for _ in range(10):
            r = self.s(cmd)
            try:
                return json.loads(r)
            except ValueError:
                time.sleep(0.3)
        return json.loads(self.s(cmd))

    def pages(self, want=None):
        """The WebView2 pages showing a message: (target, first text)."""
        found = []
        for t in json.load(urllib.request.urlopen(f"http://127.0.0.1:{self.cdp}/json/list")):
            if t.get("type") not in ("page", "webview") or "webSocketDebuggerUrl" not in t:
                continue
            p = Page(t["webSocketDebuggerUrl"])
            try:
                text = p.js("(function(){try{var c=window.__bb&&window.__bb.cur&&window.__bb.cur();return c?c.contentDocument.body.innerText.slice(0,60):null}catch(e){return null}})()")
            finally:
                p.close()
            if text and (want is None or text.startswith(want)):
                found.append((t, text))
        return found

    def page(self, want=None, tries=60):
        for _ in range(tries):
            f = self.pages(want)
            if f:
                p = Page(f[0][0]["webSocketDebuggerUrl"])
                p.req("Emulation.setFocusEmulationEnabled", enabled=True)
                return p
            time.sleep(0.25)
        raise SystemExit("flicker: no WebView2 page with a message")

    def record(self, name, steps):
        """Records `steps()` in app and outside, into OUT/name/{app,wgc}."""
        d = self.out / name
        r = self.s(f"rec start {d / 'app'}")
        if not r.startswith("ok"):
            raise SystemExit(f"flicker: rec start: {r}")
        self.wgc.start(d / "wgc")
        time.sleep(0.25)
        t0 = time.time()
        try:
            steps()
        finally:
            time.sleep(0.35)
            n_app = self.s("rec stop")
            n_wgc = self.wgc.stop()
        meta = {"case": name, "qpf": qpf(), "app": n_app, "wgc": n_wgc, "secs": round(time.time() - t0, 2)}
        (d / "meta.json").write_text(json.dumps(meta, indent=1))
        print(f"  {name}: app {n_app}, wgc {n_wgc} frames", flush=True)

    def close(self):
        self.wgc.close()
        self.app.close()
        if self.app.foreground:
            print("FAIL: mdmail came to the front:", self.app.foreground)


def hover_path(s, pts, dt):
    """The pointer along `pts` (x, y), one `hover` every `dt` seconds."""
    for x, y in pts:
        t = time.perf_counter()
        s(f"hover {x:.0f} {y:.0f}")
        rest = dt - (time.perf_counter() - t)
        if rest > 0:
            time.sleep(rest)


def line(a, b, n):
    return [(a[0] + (b[0] - a[0]) * i / n, a[1] + (b[1] - a[1]) * i / n) for i in range(n + 1)]


# ------------------------------------------------------------------ cases
# Each: (demo set, function(run)). Coordinates are the 1280x800 layout at scale 1.

def settings_rows(r):
    """The settings nav rows' centres (the first ones under the search field)."""
    r.s("settings open")
    time.sleep(0.8)
    return [(150, y) for y in range(150, 560, 36)]


def case_settings_hover(r):
    r.s("settings open")
    time.sleep(1.0)
    r.s("hover 700 400")
    time.sleep(0.4)
    def slow():
        hover_path(r.s, line((150, 120), (150, 600), 120), 1 / 60)   # ~2 s down the list
        hover_path(r.s, line((150, 600), (420, 600), 20), 1 / 60)    # off the list
    r.record("settings-hover-slow", slow)
    def fast():
        hover_path(r.s, line((150, 120), (150, 600), 16), 1 / 120)   # a flick down
        time.sleep(0.4)
        hover_path(r.s, line((150, 600), (150, 120), 16), 1 / 120)   # and up
        time.sleep(0.4)
        hover_path(r.s, line((150, 300), (600, 300), 8), 1 / 120)    # off sideways
        time.sleep(0.4)
    r.record("settings-hover-fast", fast)
    def inout():
        for _ in range(4):
            r.s("hover 150 230"); time.sleep(0.25)
            r.s("hover 600 230"); time.sleep(0.25)
    r.record("settings-hover-inout", inout)


def case_reader_bodymenu(r):
    r.s("open 2")
    time.sleep(2.5)
    page = r.page()
    time.sleep(0.5)
    def menu():
        page.rclick(60, 40)
        time.sleep(1.0)
        r.s("key escape")
        time.sleep(0.8)
        page.rclick(200, 120)
        time.sleep(0.8)
        r.s("key escape")
        time.sleep(0.8)
    r.record("reader-bodymenu", menu)
    def menu_click_away():
        page.rclick(60, 40)
        time.sleep(0.8)
        r.s("click 700 300")   # a click outside the menu (in the list) closes it
        time.sleep(0.8)
    r.record("reader-bodymenu-clickaway", menu_click_away)
    page.close()


def case_park_repeat(r):
    """The page parked under the body menu again and again: after another message (the window's
    pixels under the page are the reader's loading state) and twice on the same page (they are
    the frame that showed the last menu). Each trial is its own recording."""
    r.s("open 2")
    time.sleep(2.5)
    page = r.page()
    for k in range(int(os.environ.get("FLICKER_TRIALS", "6"))):
        r.s("open 1"); time.sleep(0.8)
        r.s("open 2"); time.sleep(1.6)
        def fresh():
            time.sleep(0.3)
            page.rclick(60, 40); time.sleep(0.6)
            r.s("key escape"); time.sleep(0.7)
            page.rclick(240, 140); time.sleep(0.6)
            r.s("key escape"); time.sleep(0.7)
        r.record(f"park-{k}", fresh)
    page.close()


def case_park_changed(r):
    """The page changed while it was live (a word selected) before it is parked again: the
    window's pixels under it are the page as it was at the last park, so a frame of them shows
    the old selection (the prime is what puts the new still there first). Run with
    MDMAIL_FLICKER_NO_PRIME=1 in the environment for the build without it."""
    r.s("open 2")
    time.sleep(2.5)
    page = r.page()
    page.rclick(60, 40); time.sleep(0.6); r.s("key escape"); time.sleep(0.8)
    spots = [(100, 62), (220, 62), (330, 62), (90, 80), (240, 80), (40, 22), (160, 62), (300, 80)]
    for k, (x, y) in enumerate(spots[: int(os.environ.get("FLICKER_TRIALS", "8"))]):
        page.mouse("mouseMoved", x, y)
        page.mouse("mousePressed", x, y, "left", 1, 2)
        page.mouse("mouseReleased", x, y, "left", 0, 2)
        time.sleep(0.5)
        def again():
            time.sleep(0.2)
            page.rclick(x, y); time.sleep(0.6)
            r.s("key escape"); time.sleep(0.7)
        r.record(f"changed-{k}", again)
    page.close()


def case_park_restyle(r, return_only=False):
    """A page shown again while it stays parked after its menu closed (the theme changes within
    the menu's fade-out), then a second menu at once: it must open over the page in the new theme,
    not over the first menu's still (v32-flicker review). Each trial is its own recording."""
    r.s("open 2")
    time.sleep(2.5)
    page = r.page()
    dark = r.j("shell")["dark"]
    for k in range(int(os.environ.get("FLICKER_TRIALS", "4"))):
        theme = "light" if dark else "dark"
        def restyle():
            page.rclick(60, 40); time.sleep(0.6)
            r.s("key escape")
            if return_only:
                time.sleep(0.035)
                if r.j("shell")["menu"] or not r.j("reader")["web"]["covered"]:
                    raise RuntimeError("theme change must start after menu close with the page still parked")
            r.s(f"theme {theme}")
            if return_only:
                time.sleep(0.75)
            else:
                page.rclick(240, 140); time.sleep(0.8)
                r.s("key escape"); time.sleep(0.7)
        r.record(f"restyle-{k}", restyle)
        time.sleep(1.0)
        dark = not dark
    page.close()


def reader_move_state(r):
    web = r.j("reader")["web"]
    if web["place"] != "Shown" or not web["slot"]:
        raise RuntimeError(f"reader WebView is not shown: {web}")
    return web["slot"]


def web_child_slots(hwnd):
    """Visible Wry child rectangles in parent client pixels, excluding parked windows."""
    origin, client = wt.POINT(), wt.RECT()
    u32.ClientToScreen(wt.HWND(hwnd), ctypes.byref(origin))
    u32.GetClientRect(wt.HWND(hwnd), ctypes.byref(client))
    slots = {}

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def child(handle, _):
        handle = wt.HWND(handle)
        name = ctypes.create_unicode_buffer(32)
        u32.GetClassNameW(handle, name, len(name))
        if name.value == "WRY_WEBVIEW" and u32.IsWindowVisible(handle):
            rect = wt.RECT()
            if u32.GetWindowRect(handle, ctypes.byref(rect)):
                x0 = max(0, rect.left - origin.x)
                x1 = min(client.right, rect.right - origin.x)
                y0 = max(0, rect.top - origin.y)
                y1 = min(client.bottom, rect.bottom - origin.y)
                if x0 < x1 and y0 < y1:
                    slots[str(handle.value)] = [x0, y0, x1, y1]
        return True

    u32.EnumChildWindows(wt.HWND(hwnd), child, 0)
    return slots


def move_trials(r, name, state, step):
    """Each sampled step moves a shown child. Keep the geometry alongside the frames."""
    for k in range(int(os.environ.get("FLICKER_TRIALS", "6"))):
        before = state(r)
        children_before = web_child_slots(r.hwnd)
        trial = f"{name}-{k}"

        def move():
            # Give WGC a stable sample on either side even for one-draw changes, such as wheel.
            # These rail hovers do not touch a reader child or its exposed strip.
            r.s("hover 26 105")
            time.sleep(0.22)
            r.s("rec mark slot-before " + json.dumps(before, separators=(",", ":")))
            step(k)
            time.sleep(0.45)
            after = state(r)
            children_after = web_child_slots(r.hwnd)
            if before == after or not any(children_after.get(h, slot) != slot for h, slot in children_before.items()):
                raise RuntimeError(f"{trial}: the child did not move: {before}")
            r.s("rec mark slot-after " + json.dumps(after, separators=(",", ":")))
            (r.out / trial / "slots.json").write_text(json.dumps({
                "before": before, "after": after,
                "children_before": children_before, "children_after": children_after,
            }))
            r.s("hover 500 66")

        r.record(trial, move)


def open_move_reader(r):
    r.s("open 2")
    time.sleep(2.5)
    r.page().close()


def drag_step(r, start, end, y):
    r.s(f"down {start} {y}")
    r.s(f"hover {end} {y}")
    time.sleep(0.12)
    r.s(f"up {end} {y}")


def case_web_splitters(r):
    open_move_reader(r)

    def split(k, list_pane):
        shell = r.j("shell")
        x = 52 + int(shell["sidebar"].split(":")[1])
        if list_pane:
            x += int(shell["list"].split(":")[1])
        drag_step(r, x, x + (48 if k % 2 == 0 else -48), 420)

    move_trials(r, "list-splitter", reader_move_state, lambda k: split(k, True))
    move_trials(r, "sidebar-splitter", reader_move_state, lambda k: split(k, False))


def case_web_sidebar(r):
    open_move_reader(r)
    move_trials(r, "sidebar-fold", reader_move_state,
                lambda k: r.s("fold on" if k % 2 == 0 else "fold off"))


def case_web_assistant(r):
    open_move_reader(r)
    move_trials(r, "assistant-toggle", reader_move_state, lambda _: r.s("key ctrl+shift+y"))
    if not r.j("assistant state")["open"]:
        r.s("assistant open")
        time.sleep(0.6)

    def resize(k):
        x = round(1280 - r.j("assistant state")["width"])
        drag_step(r, x, x + (64 if k % 2 == 0 else -64), 420)

    move_trials(r, "assistant-resize", reader_move_state, resize)


def case_web_card_scroll(r):
    r.s("open 8")
    time.sleep(2.5)
    ids = [card["id"] for card in r.j("reader")["conv"]["cards"]]
    card_id = next(i for i in ids if i.endswith("-m104"))
    r.s(f"thread {ids.index(card_id)}")
    time.sleep(2.0)
    r.page("Hi Robin").close()

    def state(run):
        conv = run.j("reader")["conv"]
        card = next(c for c in conv["cards"] if c["id"] == card_id)
        web = next(p for p in conv["pages"] if p["owner"] == card_id)
        if web["place"] != "Shown" or not card["screen"]:
            raise RuntimeError(f"card WebView is not shown: {web}")
        return {"screen": card["screen"], "scroll": conv["scroll"], "clip": web["at"]}

    move_trials(r, "card-scroll", state,
                lambda k: r.s(f"wheel 1100 650 0 {(-44 if k % 2 == 0 else 44)}"))


def case_theme_reader(r):
    """The theme switched while an HTML message is open (no menu): the page shows again in the
    new colours under the window's cross-fade."""
    r.s("open 2")
    time.sleep(2.5)
    def toggle():
        for t in ("dark", "light", "dark", "light"):
            r.s(f"theme {t}"); time.sleep(1.0)
    r.record("theme-reader", toggle)


def theme_trials(r, prefix):
    """Light -> dark and dark -> light, each its own recording (`to-dark-K`, `to-light-K`),
    FLICKER_TRIALS times (v32-flicker2): the open pages must cut or cross-fade, never show the new
    colours for a frame and then the old ones."""
    r.s("theme light"); time.sleep(1.2)
    for k in range(int(os.environ.get("FLICKER_TRIALS", "6"))):
        for t in ("dark", "light"):
            def flip():
                time.sleep(0.2)
                r.s(f"theme {t}"); time.sleep(0.9)
            r.record(f"{prefix}to-{t}-{k}", flip)
            time.sleep(0.4)


def case_theme_repeat(r):
    r.s("open 2")
    time.sleep(2.5)
    theme_trials(r, "reader-")


def case_theme_card(r):
    """A conversation with an expanded card page (and the open message's page in its card)."""
    r.s("open 8")
    time.sleep(2.5)
    ids = [c["id"] for c in r.j("reader")["conv"]["cards"]]
    cid = next(i for i in ids if i.endswith("-m104"))
    r.s(f"thread {ids.index(cid)}")
    time.sleep(2.0)
    theme_trials(r, "card-")


def case_theme_files(r):
    """A Files preview (WebView2: a PDF, a page) open while the theme changes."""
    r.s("files open")
    time.sleep(1.5)
    names = r.s("files rows").split(" | ")
    pick = next((i for e in (".pdf", ".html", ".eml", ".txt") for i, n in enumerate(names) if n.lower().endswith(e)), 0)
    r.s(f"files select {pick}"); time.sleep(0.2)
    r.s("files activate"); time.sleep(2.0)
    print("    preview:", r.s("files preview state")[:200])
    theme_trials(r, "files-")


def case_card_bodymenu(r):
    r.s("open 8")
    time.sleep(2.5)
    ids = [c["id"] for c in r.j("reader")["conv"]["cards"]]
    cid = next(i for i in ids if i.endswith("-m104"))
    r.s(f"thread {ids.index(cid)}")
    time.sleep(2.0)
    page = r.page("Hi Robin")
    def menu():
        page.rclick(30, 12)
        time.sleep(1.0)
        r.s("key escape")
        time.sleep(0.8)
    r.record("card-bodymenu", menu)
    page.close()


def case_list(r):
    r.s("hover 700 400"); time.sleep(0.3)
    def hover():
        hover_path(r.s, line((520, 140), (520, 700), 60), 1 / 60)
        time.sleep(0.3)
        hover_path(r.s, line((520, 700), (520, 140), 10), 1 / 120)
        time.sleep(0.4)
    r.record("list-hover", hover)
    def rowmenu():
        r.s("rclick 520 200"); time.sleep(0.7)
        r.s("key escape"); time.sleep(0.6)
        r.s("rclick 520 200"); time.sleep(0.5)
        r.s("rclick 520 320"); time.sleep(0.6)   # moves the menu
        r.s("key escape"); time.sleep(0.6)
    r.record("list-rowmenu", rowmenu)
    def side():
        hover_path(r.s, line((150, 150), (150, 520), 40), 1 / 60)
        time.sleep(0.4)
    r.record("sidebar-hover", side)
    def switch():
        for i in (1, 2, 3, 4, 1):
            r.s(f"open {i}"); time.sleep(0.7)
    r.record("reader-switch", switch)


def case_overlays(r):
    def account_menu():
        r.s("menu"); time.sleep(0.7)
        r.s("key down"); time.sleep(0.15); r.s("key down"); time.sleep(0.4)
        r.s("key escape"); time.sleep(0.6)
    r.record("account-menu", account_menu)
    def toast():
        r.s("toast Flicker test toast"); time.sleep(1.2)
    r.record("toast", toast)
    def palette():
        r.s("palette"); time.sleep(0.7)
        r.s("palette"); time.sleep(0.7)
    r.record("palette", palette)
    def sheet():
        r.s("sheet"); time.sleep(0.7)
        r.s("sheet"); time.sleep(0.7)
    r.record("sheet", sheet)


def case_popups(r):
    def tooltip():
        r.s("hover 26 146"); time.sleep(1.6)   # a rail button: its tip comes after the delay
        r.s("hover 26 104"); time.sleep(1.2)   # the next one (the tip moves)
        r.s("hover 700 400"); time.sleep(0.6)
    r.record("tooltip", tooltip)
    def cascade():
        r.s("rclick 520 200"); time.sleep(0.6)
        print("   ", r.s("menu-pick Tag"))
        time.sleep(0.8)
        r.s("key escape"); time.sleep(0.4)
        r.s("key escape"); time.sleep(0.6)
    r.record("cascade", cascade)
    def centre():
        r.s("centre"); time.sleep(0.7)
        r.s("centre"); time.sleep(0.7)
    r.record("centre", centre)


def case_files(r):
    r.s("files open")
    time.sleep(1.5)
    rows = r.s("files rows")
    print("    rows:", rows[:300])
    names = [x for x in rows.split(" | ")]
    # a file WebView2 shows (a PDF, a page, a message) first: that is the one that parks
    pick = next((i for e in (".pdf", ".html", ".eml", ".txt") for i, n in enumerate(names) if n.lower().endswith(e)), 0)
    def preview():
        r.s(f"files select {pick}"); time.sleep(0.2)
        r.s("files activate"); time.sleep(2.0)
        print("    preview:", r.s("files preview state")[:200])
        r.s("menu"); time.sleep(0.7)            # a popup over the preview: it parks under its still
        r.s("key escape"); time.sleep(0.8)
        r.s("files preview close"); time.sleep(0.8)
    r.record("files-preview", preview)


CASES = {
    "popups": ("mockups-html", case_popups),
    "files": ("mockups-html", case_files),
    "settings": ("mockups", case_settings_hover),
    "reader-menu": ("mockups-html", case_reader_bodymenu),
    "card-menu": ("mockups-html", case_card_bodymenu),
    "park-repeat": ("mockups-html", case_park_repeat),
    "park-changed": ("mockups-html", case_park_changed),
    "park-restyle": ("mockups-html", case_park_restyle),
    "park-restyle-return": ("mockups-html", lambda r: case_park_restyle(r, return_only=True)),
    "web-splitters": ("mockups-html", case_web_splitters),
    "web-sidebar": ("mockups-html", case_web_sidebar),
    "web-assistant": ("mockups-html", case_web_assistant),
    "web-card-scroll": ("mockups-html", case_web_card_scroll),
    "theme-reader": ("mockups-html", case_theme_reader),
    "theme-repeat": ("mockups-html", case_theme_repeat),
    "theme-card": ("mockups-html", case_theme_card),
    "theme-files": ("mockups-html", case_theme_files),
    "list": ("mockups-html", case_list),
    "overlays": ("mockups-html", case_overlays),
}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("exe", nargs="?")
    ap.add_argument("out", nargs="?")
    ap.add_argument("cases", nargs="*")
    ap.add_argument("--theme", default="light")
    ap.add_argument("--port", type=int, default=8995)
    ap.add_argument("--cdp", type=int, default=9345)
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args()
    if a.list:
        print("\n".join(CASES))
        return
    out = Path(a.out) / a.theme
    out.mkdir(parents=True, exist_ok=True)
    for name in a.cases or list(CASES):
        demo, fn = CASES[name]
        print(f"{name} ({demo}, {a.theme})", flush=True)
        r = Run(a.exe, out, mockshot.free_port(a.port), a.cdp, demo, a.theme)
        try:
            fn(r)
        finally:
            r.close()


if __name__ == "__main__":
    main()
