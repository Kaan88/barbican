"""mockshot: the mockup gate (fix-plan WP0).

For each screen named on the command line (a `docs/mockups/probes/<screen>.toml`):
  1. renders the mockup headless at 1280x800 (Chrome, the `.win` rectangle) -> <screen>-mock.png,
     and resolves the mockup's design tokens for the probe's theme;
  2. starts Barbican's demo on a throwaway profile with automation on (a background window that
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


# ---------------------------------------------------------------- the mockups (headless Chrome)

def render_mocks(jobs, out):
    """jobs: [(png name, mock stem, theme)]. Writes the PNGs; returns {theme: {token: '#rrggbb'}}."""
    from websockets.sync.client import connect
    data = out / "runtime" / "chrome"
    data.mkdir(parents=True, exist_ok=True)
    port_file = data / "DevToolsActivePort"
    port_file.unlink(missing_ok=True)
    env = dict(os.environ, TMP=str(data.parent), TEMP=str(data.parent))
    p = subprocess.Popen([CHROME, "--headless", "--disable-gpu", "--disable-extensions", "--disable-background-networking",
                          "--disable-breakpad", "--no-first-run", "--no-default-browser-check", "--hide-scrollbars",
                          "--remote-debugging-port=0", "--user-data-dir=" + str(data), "about:blank"],
                         env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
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
        for name, stem, theme in jobs:
            # a query per job, so the same mockup twice is a new load (a hash alone is not)
            url = (MOCKS / f"{stem}.html").as_uri() + f"?{name}#{theme}"
            req("Page.navigate", url=url)
            for _ in range(200):
                if evaluate(f"location.search==='?'+{json.dumps(name)}&&document.readyState==='complete'"):
                    break
                time.sleep(0.05)
            evaluate(f"document.documentElement.dataset.theme={json.dumps(theme)}")
            evaluate("(async()=>{await document.fonts.ready;await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))})()")
            r = evaluate("(()=>{const e=document.querySelector('.win');if(!e)return null;const r=e.getBoundingClientRect();return [r.x,r.y,r.width,r.height].map(Math.round)})()")
            if not r:
                print(f"  {stem}: no .win, the whole page is taken", file=sys.stderr)
                r = [0, 0, W, H]
            if (r[2], r[3]) != (W, H):
                print(f"  {stem}: .win is {r[2]}x{r[3]}, not {W}x{H}", file=sys.stderr)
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
    """Barbican's demo in automation mode on its own port, profile and folders.

    The window is a background window (`ui::background`): it never takes the keyboard or comes to
    the front. On top of that the process starts with SW_SHOWNOACTIVATE, and a watcher records
    every moment the foreground window belongs to the app, with the command being run then.
    """

    def __init__(self, exe, out, port, profile):
        self.exe, self.out, self.port = exe, out, port
        self.cmd = "(start)"
        self.foreground = []  # (seconds since start, command running)
        root = out / "runtime" / "app"
        root.mkdir(parents=True, exist_ok=True)
        env = dict(os.environ, BARBICAN_AUTOMATION="1", BARBICAN_DEMO="1", BARBICAN_PROFILE=profile,
                   BARBICAN_AUTOMATION_PORT=str(port), BARBICAN_SHOTS_DIR=str(out),
                   APPDATA=str(root), LOCALAPPDATA=str(root), TEMP=str(root), TMP=str(root),
                   WEBVIEW2_USER_DATA_FOLDER=str(root / "webview"))
        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = 4  # SW_SHOWNOACTIVATE
        self.log = open(out / "runtime" / "app.log", "ab")
        self.t0 = time.time()
        self.p = subprocess.Popen([str(exe)], env=env, startupinfo=si, stdout=self.log, stderr=self.log)
        self.stop = False
        threading.Thread(target=self._watch, daemon=True).start()
        self.sock = None
        for _ in range(100):
            try:
                self.sock = socket.create_connection(("127.0.0.1", port), timeout=30)
                break
            except OSError:
                if self.p.poll() is not None:
                    break
                time.sleep(0.2)
        if self.sock is None:
            self.close()
            raise SystemExit(f"mockshot: the app did not open port {port} (see {out / 'runtime' / 'app.log'})")
        self.f = self.sock.makefile("rw", encoding="utf-8", newline="\n")

    def _watch(self):
        u = ctypes.windll.user32
        pid = ctypes.c_ulong()
        while not self.stop and self.p.poll() is None:
            u.GetWindowThreadProcessId(u.GetForegroundWindow(), ctypes.byref(pid))
            if pid.value == self.p.pid and (not self.foreground or self.foreground[-1][1] != self.cmd):
                self.foreground.append((round(time.time() - self.t0, 2), self.cmd))
            time.sleep(0.03)

    def send(self, line):
        if line.startswith("sleep "):
            time.sleep(float(line[6:]))
            return "ok"
        self.cmd = line
        self.f.write(line + "\n")
        self.f.flush()
        return self.f.readline().rstrip("\n")

    def close(self):
        try:
            if self.sock:
                self.f.write("tray quit\n")
                self.f.flush()
            self.p.wait(timeout=8)
        except Exception:
            self.p.kill()
        self.stop = True
        self.log.close()


def capture_app(screen, cfg, exe, out, port, verbose):
    app = App(exe, out, port, "mockshot")
    notes = []
    try:
        app.send("sleep 1.5")
        for line in ["resize 1280 800", f"theme {cfg.get('theme', 'light')}"] + list(cfg.get("steps", [])) + ["sleep 0.8"]:
            r = app.send(line)
            if verbose or r.startswith(("error", "usage", "unknown", "no ")):
                print(f"    > {line} | {r[:160]}")
            if r.startswith(("error", "usage", "unknown")):
                notes.append(f"step `{line}`: {r[:120]}")
        shell = json.loads(app.send("shell"))
        if shell.get("size") != [W, H] or shell.get("scale") != 1.0:
            notes.append(f"window {shell.get('size')} at scale {shell.get('scale')}, not {W}x{H} at 1")
        if not shell.get("background") or shell.get("focused"):
            notes.append(f"background {shell.get('background')}, focused {shell.get('focused')}")
        r = app.send("screenshot " + str(out / f"{screen}-app.png"))
        if not r.startswith("ok"):
            notes.append(f"screenshot: {r}")
    finally:
        app.close()
    if app.foreground:
        notes.append("BARBICAN CAME TO THE FRONT during: " + "; ".join(f"{t}s `{c}`" for t, c in app.foreground))
    return notes, bool(app.foreground)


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
        # the length of the run of the colour at `at` (within `ctol`) through `at` along the axis
        x, y = p["at"]
        ref = px[x, y][:3]
        if "token" in p or "hex" in p:
            ref = colour_of(p, tokens)
            if not close(px[x, y][:3], ref, p.get("ctol", 3)):
                return 0, False, f"{p['expect']}±{p.get('tol', 2)}"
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
    if k == "absent":
        # no pixel of the colour (within `ctol`) in `rect`; or none darker than `darker_than`
        x0, y0, x1, y1 = p["rect"]
        if "darker_than" in p:
            lim = sum(hexrgb(p["darker_than"]))
            n = sum(1 for y in range(y0, y1 + 1, 2) for x in range(x0, x1 + 1, 2) if sum(px[x, y][:3]) < lim)
            return f"{n} px", n <= p.get("max", 0), f"none darker than {p['darker_than']}"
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
        app = app.resize(mock.size)
    diff = ImageChops.difference(mock, app).convert("L").point(lambda v: min(255, v * 3))
    diff_rgb = Image.merge("RGB", (diff, diff.point(lambda v: v // 3), diff.point(lambda v: v // 3)))
    rows = []
    marks = ImageDraw.Draw(app)
    for p in cfg.get("probe", []):
        try:
            mv, mok, want = measure(mock, p, tokens)
            av, aok, _ = measure(app, p, tokens)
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
    for i, im in enumerate((mock, app, diff_rgb)):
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
    ap.add_argument("--exe", default=os.environ.get("MOCKSHOT_EXE") or str(Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")) / "release" / "barbican.exe"))
    ap.add_argument("--out", default=str(REPO / "target" / "mockshot"))
    ap.add_argument("--port", type=int, default=8893)
    ap.add_argument("--check-only", action="store_true", help="no rendering or capture: check the PNGs in --out")
    ap.add_argument("--no-app", action="store_true", help="render the mocks and check the probes on them only")
    ap.add_argument("-v", "--verbose", action="store_true")
    a = ap.parse_args()
    out = Path(a.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    names = sorted(p.stem for p in PROBES.glob("*.toml")) if a.all else a.screens
    if not names:
        ap.error("name a screen or use --all")
    cfgs = {n: tomllib.loads((PROBES / f"{n}.toml").read_text(encoding="utf-8")) for n in names}
    tok_file = out / "tokens.json"
    if a.check_only:
        tokens = json.loads(tok_file.read_text())
    else:
        print("rendering mockups ...")
        tokens = render_mocks([(n, c["mock"], c.get("theme", "light")) for n, c in cfgs.items()], out)
        old = json.loads(tok_file.read_text()) if tok_file.exists() else {}
        old.update(tokens)
        tokens = old
        tok_file.write_text(json.dumps(tokens, indent=1))
    exe = Path(a.exe)
    report, summary, front = [], [], False
    for n, c in cfgs.items():
        notes = []
        if not (a.check_only or a.no_app):
            if not exe.exists():
                raise SystemExit(f"mockshot: no app at {exe} (build it, or --exe)")
            print(f"capturing {n} ...")
            notes, fg = capture_app(n, c, exe, out, a.port, a.verbose)
            front |= fg
        if a.no_app:
            (out / f"{n}-app.png").write_bytes((out / f"{n}-mock.png").read_bytes())
        rows = check(n, c, tokens.get(c.get("theme", "light"), {}), out)
        report.append(table(n, rows, notes))
        summary.append((n, sum(r[7] for r in rows), len(rows), sum(not r[6] for r in rows)))
    head = ["# mockshot", "", f"app: {exe}" + ("" if not (a.check_only or a.no_app) else " (not run)"),
            f"Barbican came to the front: {'YES' if front else 'no'}", "",
            "| screen | app pass | probes | bad probes (fail on mock) |", "|---|---|---|---|"]
    head += [f"| {n} | {ok} | {t} | {b} |" for n, ok, t, b in summary]
    text = "\n".join(head) + "\n\n" + "\n".join(report)
    (out / "report.md").write_text(text, encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8")
    print(text)
    print(f"written to {out}")
    return 1 if any(ok < t for _, ok, t, _ in summary) else 0


if __name__ == "__main__":
    sys.exit(main())
