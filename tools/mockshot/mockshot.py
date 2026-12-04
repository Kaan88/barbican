"""mockshot: the mockup gate (fix-plan WP0).

For each screen named on the command line (a `docs/mockups/probes/<screen>.toml`):
  1. renders the mockup headless at 1280x800 (Chrome, the `.win` rectangle) -> <screen>-mock.png,
     and resolves the mockup's design tokens for the probe's theme;
  2. starts mdmail's demo on a throwaway profile with automation on (a background window that
     never takes the focus), runs the probe file's `steps`, and takes `screenshot` -> <screen>-app.png;
  3. checks every probe on both pictures (a probe that fails on the mock is a bad probe), writes
     <screen>-diff.png, <screen>-composite.png (mock | app | diff) and a pass/fail table.

  python tools/mockshot/mockshot.py mail-3pane settings-shell
  python tools/mockshot/mockshot.py --all
  python tools/mockshot/mockshot.py --check-only mail-3pane   (reuse the PNGs already in --out)

Needs Python 3.11+, Pillow, websockets, Chrome. See README.md.
"""
import argparse, base64, ctypes, json, os, socket, statistics, subprocess, sys, threading, time, tomllib, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
MOCKS = REPO / "docs" / "mockups"
PROBES = MOCKS / "probes"
W, H = 1280, 800
CHROME = r"C:\Program Files\Google\Chrome\Application\chrome.exe"
TOKENS = ["page", "pane", "bar", "field", "popup", "popup-line", "text", "muted", "on", "line", "accent",
          "danger", "hover", "card-fill", "selection", "success-fill", "warning-fill", "warning-line",
          "dialog-footer-fill"]


class PrivateDesktopAbort(SystemExit):
    """End the run immediately when its isolation cannot be verified."""


class _JobLimits(ctypes.Structure):
    _fields_ = [("a", ctypes.c_int64 * 2), ("LimitFlags", ctypes.c_uint32), ("b", ctypes.c_size_t * 2),
                ("ActiveProcessLimit", ctypes.c_uint32), ("Affinity", ctypes.c_size_t), ("PriorityClass", ctypes.c_uint32),
                ("SchedulingClass", ctypes.c_uint32), ("io", ctypes.c_uint64 * 6), ("c", ctypes.c_size_t * 4)]


_JOB = None


def tie_to_job(proc):
    """Puts `proc` in a job closed with this process: a killed or crashed run leaves no Chrome or
    mdmail behind (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)."""
    global _JOB
    k = ctypes.windll.kernel32
    k.CreateJobObjectW.restype = ctypes.c_void_p
    k.OpenProcess.restype = ctypes.c_void_p
    if _JOB is None:
        _JOB = k.CreateJobObjectW(None, None)
        info = _JobLimits()
        info.LimitFlags = 0x2000
        k.SetInformationJobObject(ctypes.c_void_p(_JOB), 9, ctypes.byref(info), ctypes.sizeof(info))
    h = k.OpenProcess(0x0101, False, proc.pid)  # PROCESS_SET_QUOTA | PROCESS_TERMINATE
    if h:
        k.AssignProcessToJobObject(ctypes.c_void_p(_JOB), ctypes.c_void_p(h))
        k.CloseHandle(ctypes.c_void_p(h))


def port_free(port):
    s = socket.socket()
    try:
        s.bind(("127.0.0.1", port))
        return True
    except OSError:
        return False
    finally:
        s.close()


def free_port(start):
    """`start` when nothing listens there, else the next free one."""
    for p in range(start, start + 200):
        if port_free(p):
            return p
    raise SystemExit("mockshot: no free port")


def listener_pid(port):
    """The pid listening on IPv4 `port` (GetExtendedTcpTable, listeners only; no text to parse), or None."""
    iphlp = ctypes.windll.iphlpapi
    size = ctypes.c_ulong(0)
    iphlp.GetExtendedTcpTable(None, ctypes.byref(size), False, 2, 3, 0)  # AF_INET, TCP_TABLE_OWNER_PID_LISTENER
    buf = ctypes.create_string_buffer(size.value + 4096)
    size = ctypes.c_ulong(len(buf))
    if iphlp.GetExtendedTcpTable(buf, ctypes.byref(size), False, 2, 3, 0) != 0:
        return None
    n = ctypes.c_ulong.from_buffer(buf).value
    rows = (ctypes.c_ulong * 6 * n).from_buffer(buf, 4)  # state, local addr, local port, remote addr, remote port, pid
    for r in rows:
        lport = ((r[2] & 0xFF) << 8) | ((r[2] >> 8) & 0xFF)
        if lport == port:
            return int(r[5])
    return None


# ---------------------------------------------------------------- the mockups (headless Chrome)

def window_size(cfg):
    return tuple(cfg.get("size", (W, H)))


def render_mocks(jobs, out, private_desktop=False):
    """Render each probe configuration and return the resolved tokens by theme."""
    from websockets.sync.client import connect
    data = out / "runtime" / "chrome"
    data.mkdir(parents=True, exist_ok=True)
    port_file = data / "DevToolsActivePort"
    port_file.unlink(missing_ok=True)
    env = dict(os.environ, TMP=str(data.parent), TEMP=str(data.parent))
    args = ["--headless", "--disable-gpu", "--disable-extensions", "--disable-background-networking",
            "--disable-breakpad", "--no-first-run", "--no-default-browser-check", "--hide-scrollbars",
            "--remote-debugging-port=0", "--user-data-dir=" + str(data), "about:blank"]
    if private_desktop:
        from private_desktop import PrivateProcess
        with (data.parent / "chrome.log").open("wb") as log:
            p = PrivateProcess(CHROME, env, log, args)
    else:
        p = subprocess.Popen([CHROME, *args], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    tie_to_job(p)
    tokens = {}
    try:
        ws = None
        for _ in range(150):
            try:
                port = port_file.read_text().splitlines()[0]
                tabs = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list"))
                ws = connect(next(t["webSocketDebuggerUrl"] for t in tabs if t["type"] == "page"), max_size=None)
                break
            except Exception:
                time.sleep(0.1)
        if ws is None:
            raise SystemExit("mockshot: headless Chrome did not start")
        if private_desktop and not p.desktop_verified():
            raise PrivateDesktopAbort("mockshot: Chrome did not start on the private desktop")
        seq = [0]

        def req(method, **params):
            seq[0] += 1
            ws.send(json.dumps(dict(id=seq[0], method=method, params=params)))
            while True:
                m = json.loads(ws.recv(timeout=20))
                if m.get("id") == seq[0]:
                    if "error" in m:
                        raise ValueError(m)
                    return m["result"]

        def evaluate(js):
            return req("Runtime.evaluate", expression=js, returnByValue=True, awaitPromise=True)["result"].get("value")

        req("Page.enable")
        # a viewport larger than the window, so the catalogue's header does not crop it
        req("Emulation.setDeviceMetricsOverride", width=1440, height=990, deviceScaleFactor=1, mobile=False)
        for name, cfg in jobs:
            stem = cfg["mock"]
            theme = cfg.get("theme", "light")
            width, height = window_size(cfg)
            # a query per job, so the same mockup twice is a new load (a hash alone is not)
            url = (MOCKS / f"{stem}.html").as_uri() + f"?{name}#{theme}"
            req("Page.navigate", url=url)
            for _ in range(200):
                if evaluate(f"location.search==='?'+{json.dumps(name)}&&document.readyState==='complete'"):
                    break
                time.sleep(0.05)
            evaluate(f"document.documentElement.dataset.theme={json.dumps(theme)}")
            if "size" in cfg:
                evaluate(f"Object.assign(document.querySelector('.win').style,"
                         f"{{width:'{width}px',height:'{height}px'}})")
            if "compact" in cfg:
                evaluate(f"document.querySelector('.win').dataset.compact={json.dumps(cfg['compact'])}")
            evaluate("(async()=>{await document.fonts.ready;await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))})()")
            r = evaluate("(()=>{const e=document.querySelector('.win');if(!e)return null;const r=e.getBoundingClientRect();return [r.x,r.y,r.width,r.height].map(Math.round)})()")
            if not r:
                print(f"  {stem}: no .win, the whole page is taken", file=sys.stderr)
                r = [0, 0, width, height]
            if (r[2], r[3]) != (width, height):
                print(f"  {stem}: .win is {r[2]}x{r[3]}, expected {width}x{height}", file=sys.stderr)
            clip = dict(x=r[0], y=r[1], width=r[2], height=r[3], scale=1)
            (out / f"{name}-mock.png").write_bytes(base64.b64decode(req("Page.captureScreenshot", clip=clip)["data"]))
            if theme not in tokens:
                js = ("(()=>{const d=document.createElement('div');document.querySelector('.win').appendChild(d);const o={};"
                      f"for(const t of {json.dumps(TOKENS)}){{d.style.background='';d.style.background='var(--'+t+')';"
                      "const c=getComputedStyle(d).backgroundColor;if(c&&c!=='rgba(0, 0, 0, 0)')o[t]=c}d.remove();return o})()")
                tokens[theme] = {k: css_hex(v) for k, v in (evaluate(js) or {}).items() if css_hex(v)}
        req("Browser.close")
    finally:
        try:
            p.wait(timeout=5)
        except Exception:
            p.kill()
        if private_desktop:
            p.close()
    return tokens


def css_hex(v):
    """'rgb(1, 2, 3)' / 'rgba(..)' / 'color(srgb r g b)' -> '#rrggbb' (None if not parsable)."""
    v = v.strip()
    try:
        if v.startswith("rgb"):
            n = [float(x) for x in v[v.index("(") + 1:-1].replace("/", ",").split(",")[:3]]
            return "#%02x%02x%02x" % tuple(round(x) for x in n)
        if v.startswith("color(srgb"):
            n = [float(x) for x in v[11:-1].split("/")[0].split()[:3]]
            return "#%02x%02x%02x" % tuple(round(x * 255) for x in n)
    except ValueError:
        pass
    return None


# ---------------------------------------------------------------- the app (automation channel)

class App:
    """mdmail's demo in automation mode on its own port, profile and folders.

    The window is a background window (`ui::background`): it never takes the keyboard or comes to
    the front. On top of that the process starts with SW_SHOWNOACTIVATE, and a watcher records
    every moment the foreground window belongs to the app, with the command being run then.
    """

    def __init__(self, exe, out, port, profile, demo="1", login_fixture=None, first_start_fixture=False, removed_draft_fixture=False, private_desktop=False):
        self.exe, self.out, self.port = exe, out, port
        self.cmd = "(start)"
        self.foreground = []  # (seconds since start, command running)
        root = out / "runtime" / "app"
        # a fresh profile per screen: settings a screen's steps change do not leak to the next
        import shutil
        shutil.rmtree(root, ignore_errors=True)
        root.mkdir(parents=True, exist_ok=True)
        profile_dir = root / "mdmail" / "profiles" / profile
        if login_fixture:
            profile_dir.mkdir(parents=True, exist_ok=True)
            # Only the demo's in-memory backend loads this file.
            shutil.copyfile(MOCKS / "fixtures" / login_fixture, profile_dir / "demo-logins.json")
        if first_start_fixture:
            (profile_dir / "recovery").mkdir(parents=True, exist_ok=True)
            (profile_dir / "login.txt").write_text("\nmail\n", encoding="utf-8")
            (profile_dir / "recovery" / "drafts.json").write_bytes(b"opaque fixture\xff")
            (profile_dir / "calendar.json").write_bytes(b"{not parsed")
        if removed_draft_fixture:
            recovery = profile_dir / "accounts-data-v6" / "recovery"
            recovery.mkdir(parents=True, exist_ok=True)
            draft = {"id": "removed-fixture", "account": "00000000-0000-4000-8000-000000000077",
                     "subject": "Draft from the removed login", "text": "Please keep this local draft.",
                     "attachments": [], "html": None}
            (recovery / "drafts.json").write_text(json.dumps({"drafts": [draft]}), encoding="utf-8")
        if not port_free(port):
            raise SystemExit(f"mockshot: port {port} is taken: another app would be driven")
        env = dict(os.environ, MDMAIL_AUTOMATION="1", MDMAIL_DEMO=demo, MDMAIL_PROFILE=profile,
                   MDMAIL_AUTOMATION_PORT=str(port), MDMAIL_SHOTS_DIR=str(out),
                   APPDATA=str(root), LOCALAPPDATA=str(root), TEMP=str(root), TMP=str(root),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "webview"))
        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = 4  # SW_SHOWNOACTIVATE
        self.log = open(out / "runtime" / "app.log", "ab")
        self.t0 = time.time()
        self.private_desktop = private_desktop
        if private_desktop:
            from private_desktop import PrivateProcess
            self.p = PrivateProcess(exe, env, self.log)
        else:
            self.p = subprocess.Popen([str(exe)], env=env, startupinfo=si, stdout=self.log, stderr=self.log)
        tie_to_job(self.p)
        self.stop = False
        threading.Thread(target=self._watch, daemon=True).start()
        self.sock = None
        # connect only once our child is the one listening: never drive (or quit) another app
        for _ in range(150):
            if self.p.poll() is not None:
                break
            owner = listener_pid(port)
            if owner is not None and owner != self.p.pid:
                self.close()
                raise SystemExit(f"mockshot: port {port} is held by pid {owner}, not our app (pid {self.p.pid})")
            if owner == self.p.pid:
                try:
                    self.sock = socket.create_connection(("127.0.0.1", port), timeout=30)
                    break
                except OSError:
                    pass
            time.sleep(0.2)
        if self.sock is None:
            self.close()
            raise SystemExit(f"mockshot: the app did not open port {port} (see {out / 'runtime' / 'app.log'})")
        self.f = self.sock.makefile("rw", encoding="utf-8", newline="\n")
        if private_desktop and not self.p.desktop_verified():
            self.p.kill()
            self.close()
            raise PrivateDesktopAbort("mockshot: mdmail did not start on the private desktop")

    def _watch(self):
        u = ctypes.windll.user32
        pid = ctypes.c_ulong()
        while not self.stop and self.p.poll() is None:
            u.GetWindowThreadProcessId(u.GetForegroundWindow(), ctypes.byref(pid))
            if pid.value == self.p.pid and (not self.foreground or self.foreground[-1][1] != self.cmd):
                self.foreground.append((round(time.time() - self.t0, 2), self.cmd))
            time.sleep(0.03)

    def send(self, line):
        if self.private_desktop and self.foreground:
            raise PrivateDesktopAbort(f"mockshot: mdmail came to the foreground during {self.foreground[-1][1]}")
        if line.startswith("sleep "):
            time.sleep(float(line[6:]))
            return "ok"
        self.cmd = line
        self.f.write(line + "\n")
        self.f.flush()
        try:
            r = self.f.readline()
        except (OSError, socket.timeout):
            return "timeout (no answer)"
        return r.rstrip("\n") if r else "timeout (connection closed)"

    def close(self):
        try:
            if self.sock and self.p.poll() is None and listener_pid(self.port) == self.p.pid:
                self.f.write("tray quit\n")
                self.f.flush()
            self.p.wait(timeout=8)
        except Exception:
            self.p.kill()
        self.stop = True
        self.log.close()
        if self.private_desktop:
            self.p.close()


def capture_app(screen, cfg, exe, out, port, verbose, private_desktop=False):
    """Returns (notes, came to the front, failed): any failed note fails the screen."""
    shot = out / f"{screen}-app.png"
    shot.unlink(missing_ok=True)  # never check a stale capture
    # the mail screens run on the mockup data set (the mockups' own senders, folders and tags), the
    # rest on the old demo; a probe file may say `demo = "1"` or `demo = "mockups"`
    demo = cfg.get("demo") or ("mockups" if str(cfg.get("mock", screen)).startswith("mail-") else "1")
    app = App(exe, out, port, "mockshot", demo, cfg.get("login_fixture"), cfg.get("first_start_fixture", False), cfg.get("removed_draft_fixture", False), private_desktop)
    notes, failed = [], False
    try:
        app.send("sleep 1.5")
        width, height = window_size(cfg)
        for line in [f"resize {width} {height}", f"theme {cfg.get('theme', 'light')}"] + list(cfg.get("steps", [])) + ["sleep 0.8"]:
            # "CMD ?? TEXT": the answer to CMD must contain TEXT (a step that answers ok but set
            # the wrong thing fails)
            line, _, want = line.partition(" ?? ")
            r = app.send(line)
            bad = r.startswith(("error", "usage", "unknown", "no ", "timeout", "refused")) or bool(want and want not in r)
            if verbose or bad:
                print(f"    > {line} | {r[:160]}")
            if bad:
                notes.append(f"FAIL step `{line}`: {r[:120]}")
                failed = True
        try:
            shell = json.loads(app.send("shell"))
        except ValueError:
            shell = {}
        if shell.get("size") != [width, height] or shell.get("scale") != 1.0:
            notes.append(f"FAIL window {shell.get('size')} at scale {shell.get('scale')}, expected {width}x{height} at 1")
            failed = True
        if not shell.get("background") or shell.get("focused"):
            notes.append(f"FAIL background {shell.get('background')}, focused {shell.get('focused')}")
            failed = True
        r = app.send("screenshot " + str(shot))
        if not r.startswith("ok") or not shot.exists():
            notes.append(f"FAIL screenshot: {r}")
            failed = True
    finally:
        app.close()
    if app.foreground:
        if private_desktop:
            raise PrivateDesktopAbort(f"mockshot: mdmail came to the foreground during {app.foreground[-1][1]}")
        notes.append("FAIL MDMAIL CAME TO THE FRONT during: " + "; ".join(f"{t}s `{c}`" for t, c in app.foreground))
        failed = True
    return notes, bool(app.foreground), failed


# ---------------------------------------------------------------- probes

def hexrgb(h):
    h = h.lstrip("#")
    return tuple(int(h[i:i + 2], 16) for i in (0, 2, 4))


def close(a, b, tol):
    return all(abs(x - y) <= tol for x, y in zip(a, b))


def colour_of(p, tokens):
    """The probe's colour: `token` (a mockup token of the probe's theme) or `hex`."""
    if "token" in p:
        t = p["token"].removeprefix("--")
        if t not in tokens:
            raise KeyError(f"token --{t} is not in the mockup")
        return hexrgb(tokens[t])
    return hexrgb(p["hex"]) if "hex" in p else None


def ink_profile(im, p, tokens):
    """Along `axis` from `from` to `to`: for each position, whether the line (`line` or the `band`
    across it) has a pixel more than `delta` away from the background (`bg` token/hex, else the
    pixel at the start). Returns (positions, flags)."""
    axis, a, b = p["axis"], p["from"], p["to"]
    band = p.get("band") or [p["line"], p["line"]]
    bg = hexrgb(p["bg"]) if str(p.get("bg", "")).startswith("#") else (
        hexrgb(tokens[p["bg"].removeprefix("--")]) if "bg" in p else None)
    delta = p.get("delta", 24)
    px = im.load()

    def get(pos, c):
        return px[pos, c] if axis == "x" else px[c, pos]

    if bg is None:
        bg = get(a, band[0])
    step = 1 if b >= a else -1
    pos = list(range(a, b + step, step))
    flags = [any(not close(get(q, c), bg, delta) for c in range(band[0], band[1] + 1)) for q in pos]
    return pos, flags


def measure(im, p, tokens):
    """(value, passed, shown) for one probe on one picture."""
    k = p["kind"]
    px = im.load()
    if k == "color":
        got = px[p["at"][0], p["at"][1]][:3]
        want = colour_of(p, tokens)
        return "#%02x%02x%02x" % got, close(got, want, p.get("tol", 3)), "#%02x%02x%02x" % want
    if k == "not-color":
        got = px[p["at"][0], p["at"][1]][:3]
        want = colour_of(p, tokens)
        return "#%02x%02x%02x" % got, not close(got, want, p.get("tol", 3)), "not #%02x%02x%02x" % want
    if k == "edge":
        # the first position where the line has ink (or, with `color`, matches that colour)
        if "token" in p or "hex" in p:
            want = colour_of(p, tokens)
            band = p.get("band") or [p["line"], p["line"]]
            step = 1 if p["to"] >= p["from"] else -1
            hit = next((q for q in range(p["from"], p["to"] + step, step) if any(close(
                (px[q, c] if p["axis"] == "x" else px[c, q])[:3], want, p.get("ctol", 3)) for c in range(band[0], band[1] + 1))), None)
        else:
            pos, flags = ink_profile(im, p, tokens)
            hit = next((q for q, f in zip(pos, flags) if f), None)
        return hit, hit is not None and abs(hit - p["expect"]) <= p.get("tol", 2), f"{p['expect']}±{p.get('tol', 2)}"
    if k == "pitch":
        # the median distance between the starts of ink runs along the axis
        pos, flags = ink_profile(im, p, tokens)
        starts = [q for i, (q, f) in enumerate(zip(pos, flags)) if f and (i == 0 or not flags[i - 1])]
        gaps = [b - a for a, b in zip(starts, starts[1:]) if b - a >= p.get("min", 8)]
        got = statistics.median(gaps) if gaps else None
        return got, got is not None and abs(got - p["expect"]) <= p.get("tol", 1), f"{p['expect']}±{p.get('tol', 1)}"
    if k == "span":
        # the length of the run of the colour at `at` (within `ctol`) through `at` along the axis;
        # with `scan = [a, b]`, the longest such run with `at` moved across a..b (the other axis)
        # (`along = [a, b, step]` also moves `at` along the axis); `chroma = N`: a start pixel
        # that is not coloured counts 0 (a tile's rows, not the background)
        if "scan" in p or "along" in p:
            best = None
            sa, sb = p.get("scan", [None, None])
            al = p.get("along", [None, None, 1])
            for c in (range(sa, sb + 1) if sa is not None else [None]):
                for g in (range(al[0], al[1] + 1, al[2]) if al[0] is not None else [None]):
                    x, y = p["at"]
                    if p["axis"] == "y":
                        x, y = (c if c is not None else x), (g if g is not None else y)
                    else:
                        x, y = (g if g is not None else x), (c if c is not None else y)
                    q = {k2: v for k2, v in p.items() if k2 not in ("scan", "along")}
                    q["at"] = [x, y]
                    r = measure(im, q, tokens)
                    if best is None or r[0] > best[0]:
                        best = r
            return best
        x, y = p["at"]
        if "chroma" in p and max(px[x, y][:3]) - min(px[x, y][:3]) <= p["chroma"]:
            return 0, abs(p["expect"]) <= p.get("tol", 2), f"{p['expect']}±{p.get('tol', 2)}"
        ref = px[x, y][:3]
        if "token" in p or "hex" in p:
            ref = colour_of(p, tokens)
            if not close(px[x, y][:3], ref, p.get("ctol", 3)):
                return 0, abs(p["expect"]) <= p.get("tol", 2), f"{p['expect']}±{p.get('tol', 2)}"
        ctol = p.get("ctol", 3)
        dx, dy = (1, 0) if p["axis"] == "x" else (0, 1)
        lo = hi = 0
        while 0 <= x - (lo + 1) * dx < im.width and 0 <= y - (lo + 1) * dy < im.height and close(px[x - (lo + 1) * dx, y - (lo + 1) * dy][:3], ref, ctol):
            lo += 1
        while 0 <= x + (hi + 1) * dx < im.width and 0 <= y + (hi + 1) * dy < im.height and close(px[x + (hi + 1) * dx, y + (hi + 1) * dy][:3], ref, ctol):
            hi += 1
        got = lo + hi + 1
        return got, abs(got - p["expect"]) <= p.get("tol", 2), f"{p['expect']}±{p.get('tol', 2)}"
    if k == "ink-height":
        # the height of the ink in `rect` (x0, y0, x1, y1): a text size check, cap to baseline
        # when the rect holds capitals and no descenders
        x0, y0, x1, y1 = p["rect"]
        bg = px[x0, y0][:3]
        rows = [y for y in range(y0, y1 + 1) if any(not close(px[x, y][:3], bg, p.get("delta", 60)) for x in range(x0, x1 + 1))]
        got = (rows[-1] - rows[0] + 1) if rows else 0
        return got, abs(got - p["expect"]) <= p.get("tol", 1), f"{p['expect']}±{p.get('tol', 1)}"
    if k == "ink-width":
        # the width of the ink in `rect`: a text size check on a known string (its width at the
        # named size, from the font's metrics)
        x0, y0, x1, y1 = p["rect"]
        bg = px[x0, y0][:3]
        d = p.get("delta", 40)
        cols = [x for x in range(x0, x1 + 1) if any(max(abs(a - b) for a, b in zip(px[x, y][:3], bg)) > d for y in range(y0, y1 + 1))]
        got = (cols[-1] - cols[0] + 1) if cols else 0
        return got, abs(got - p["expect"]) <= p.get("tol", 4), f"{p['expect']}±{p.get('tol', 4)}"
    if k == "absent":
        # no pixel of the colour (within `ctol`) in `rect`; or none darker than `darker_than`
        x0, y0, x1, y1 = p["rect"]
        if "darker_than" in p:
            lim = sum(hexrgb(p["darker_than"]))
            n = sum(1 for y in range(y0, y1 + 1, 2) for x in range(x0, x1 + 1, 2) if sum(px[x, y][:3]) < lim)
            return f"{n} px", n <= p.get("max", 0), f"none darker than {p['darker_than']}"
        if "saturated" in p:
            # coloured pixels (max - min channel above the value): avatar tiles, tag dots
            s = p["saturated"]
            if "min_run" in p:
                # rows holding a run of at least `min_run` coloured pixels: a tile, not the
                # coloured fringes of subpixel text
                n = 0
                for y in range(y0, y1 + 1):
                    run = 0
                    for x in range(x0, x1 + 1):
                        run = run + 1 if max(px[x, y][:3]) - min(px[x, y][:3]) > s else 0
                        if run >= p["min_run"]:
                            n += 1
                            break
                return f"{n} rows", n <= p.get("max", 0), f"no colour run >= {p['min_run']} px"
            n = sum(1 for y in range(y0, y1 + 1) for x in range(x0, x1 + 1) if max(px[x, y][:3]) - min(px[x, y][:3]) > s)
            return f"{n} px", n <= p.get("max", 0), f"no colour (chroma > {s})"
        want = colour_of(p, tokens)
        n = sum(1 for y in range(y0, y1 + 1) for x in range(x0, x1 + 1) if close(px[x, y][:3], want, p.get("ctol", 3)))
        return f"{n} px", n <= p.get("max", 0), "none of " + p.get("token", p.get("hex", ""))
    if k == "present":
        x0, y0, x1, y1 = p["rect"]
        want = colour_of(p, tokens)
        n = sum(1 for y in range(y0, y1 + 1) for x in range(x0, x1 + 1) if close(px[x, y][:3], want, p.get("ctol", 3)))
        return f"{n} px", n >= p.get("min", 1), f">={p.get('min', 1)} px of " + p.get("token", p.get("hex", ""))
    raise ValueError(f"unknown probe kind {k}")


def check(screen, cfg, tokens, out):
    from PIL import Image, ImageChops, ImageDraw
    mock = Image.open(out / f"{screen}-mock.png").convert("RGB")
    app = Image.open(out / f"{screen}-app.png").convert("RGB")
    if app.size != mock.size:
        # never scaled to fit: the probes' pixels would not be the app's
        raise ValueError(f"app picture is {app.size[0]}x{app.size[1]}, mock {mock.size[0]}x{mock.size[1]}")
    diff = ImageChops.difference(mock, app).convert("L").point(lambda v: min(255, v * 3))
    diff_rgb = Image.merge("RGB", (diff, diff.point(lambda v: v // 3), diff.point(lambda v: v // 3)))
    rows = []
    marked = app.copy()  # marks go on a copy, never on the picture later probes measure
    marks = ImageDraw.Draw(marked)
    for p in cfg.get("probe", []):
        try:
            # `on_mock`: keys that differ on the mock (a mock that lays out several states side by side)
            mv, mok, mwant = measure(mock, dict(p, **p.get("on_mock", {})), tokens)
            av, aok, want = measure(app, p, tokens)
            if mwant != want:
                want = f"{want} (mock {mwant})"
        except (KeyError, IndexError, ValueError) as e:
            rows.append((p.get("id", "?"), p.get("pkg", ""), p["kind"], "probe error", "", str(e), False, False))
            continue
        rows.append((p.get("id", "?"), p.get("pkg", ""), p["kind"], want, str(mv), str(av), mok, aok))
        x, y = (p.get("at") or (p.get("rect") or [None, None])[:2])
        if x is None and "line" in p:
            x, y = (p["expect"], p["line"]) if p["axis"] == "x" else (p["line"], p["expect"])
        if x is not None:
            colour = (0, 200, 0) if aok else (230, 0, 0)
            marks.rectangle([x - 4, y - 4, x + 4, y + 4], outline=colour, width=2)
    diff_rgb.save(out / f"{screen}-diff.png")
    comp = Image.new("RGB", (mock.width * 3 + 16, mock.height), (128, 128, 128))
    for i, im in enumerate((mock, marked, diff_rgb)):
        comp.paste(im, (i * (mock.width + 8), 0))
    comp.save(out / f"{screen}-composite.png")
    return rows


def table(screen, rows, notes):
    ok = sum(1 for r in rows if r[7])
    bad_probe = sum(1 for r in rows if not r[6])
    lines = [f"## {screen}: {ok}/{len(rows)} pass" + (f" ({bad_probe} probe(s) fail on the mock too: check the probe)" if bad_probe else ""), "",
             "| probe | pkg | kind | expect | mock | app | result |", "|---|---|---|---|---|---|---|"]
    for pid, pkg, kind, want, mv, av, mok, aok in rows:
        res = "PASS" if aok else "FAIL"
        if not mok:
            res += " (mock fails: bad probe?)"
        lines.append(f"| {pid} | {pkg} | {kind} | {want} | {mv} | {av} | {res} |")
    for n in notes:
        lines.append(f"\n- note: {n}")
    return "\n".join(lines) + "\n"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("screens", nargs="*", help="probe file stems in docs/mockups/probes")
    ap.add_argument("--all", action="store_true", help="every probe file")
    ap.add_argument("--exe", default=os.environ.get("MOCKSHOT_EXE") or str(Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")) / "release" / "mdmail.exe"))
    ap.add_argument("--out", default=str(REPO / "target" / "mockshot"))
    ap.add_argument("--port", type=int, default=8893)
    ap.add_argument("--private-desktop", action="store_true", help="launch Chrome and mdmail on unswitched private Windows desktops")
    ap.add_argument("--check-only", action="store_true", help="no rendering or capture: check the PNGs in --out")
    ap.add_argument("--no-app", action="store_true", help="render the mocks and check the probes on them only")
    ap.add_argument("-v", "--verbose", action="store_true")
    a = ap.parse_args()
    out = Path(a.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    (out / "report.md").unlink(missing_ok=True)  # a crashed run leaves no old verdict behind
    names = sorted(p.stem for p in PROBES.glob("*.toml")) if a.all else a.screens
    if not names:
        ap.error("name a screen or use --all")
    cfgs = {n: tomllib.loads((PROBES / f"{n}.toml").read_text(encoding="utf-8")) for n in names}
    tok_file = out / "tokens.json"
    if a.check_only:
        tokens = json.loads(tok_file.read_text())
    else:
        print("rendering mockups ...")
        tokens = render_mocks(cfgs.items(), out, a.private_desktop)
        old = json.loads(tok_file.read_text()) if tok_file.exists() else {}
        old.update(tokens)
        tokens = old
        tok_file.write_text(json.dumps(tokens, indent=1))
    exe = Path(a.exe)
    port = None
    report, summary, front = [], [], False
    for n, c in cfgs.items():
        notes, failed = [], False
        if not (a.check_only or a.no_app):
            if not exe.exists():
                raise SystemExit(f"mockshot: no app at {exe} (build it, or --exe)")
            # the asked port when free, else the next free one: never someone else's app
            port = free_port(a.port)
            if port != a.port:
                print(f"  port {a.port} is taken; using {port}")
            print(f"capturing {n} ...")
            try:
                notes, fg, failed = capture_app(n, c, exe, out, port, a.verbose, a.private_desktop)
            except PrivateDesktopAbort:
                raise
            except SystemExit as e:
                notes, fg, failed = [f"FAIL capture: {e}"], False, True
            front |= fg
        if a.no_app:
            (out / f"{n}-app.png").write_bytes((out / f"{n}-mock.png").read_bytes())
        rows = []
        if not c.get("probe"):
            notes.append("FAIL no probes in this file")
            failed = True
        if (out / f"{n}-app.png").exists():
            try:
                rows = check(n, c, tokens.get(c.get("theme", "light"), {}), out)
            except ValueError as e:
                notes.append(f"FAIL {e}")
                failed = True
        else:
            notes.append("FAIL no app picture")
            failed = True
        report.append(table(n, rows, notes))
        ok, bad = sum(r[7] for r in rows), sum(not r[6] for r in rows)
        failed |= bad > 0 or ok < len(rows)
        summary.append((n, ok, len(rows), bad, failed))
    head = ["# mockshot", "", f"app: {exe}" + ("" if not (a.check_only or a.no_app) else " (not run)"),
            f"mdmail came to the front: {'YES' if front else 'no'}",
            f"private desktop required: {'yes' if a.private_desktop else 'no'}", "",
            "| screen | app pass | probes | bad probes (fail on mock) | screen |", "|---|---|---|---|---|"]
    head += [f"| {n} | {ok} | {t} | {b} | {'FAIL' if f else 'pass'} |" for n, ok, t, b, f in summary]
    text = "\n".join(head) + "\n\n" + "\n".join(report)
    (out / "report.md").write_text(text, encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8")
    print(text)
    print(f"written to {out}")
    return 1 if front or any(f for *_, f in summary) else 0


if __name__ == "__main__":
    sys.exit(main())
