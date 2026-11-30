# mockshot: the mockup gate (fix-plan WP0)

Renders a mockup, captures Barbican's demo in the same state, and checks the probes in
`docs/mockups/probes/<screen>.toml` on both pictures.

    python tools/mockshot/mockshot.py mail-3pane settings-shell
    python tools/mockshot/mockshot.py --all
    python tools/mockshot/mockshot.py --no-app mail-3pane     # check the probes on the mock only
    python tools/mockshot/mockshot.py --check-only mail-3pane # re-check the PNGs already written

Needs Python 3.11+, Pillow, websockets, Chrome, and a release build (`--exe`, default
`$CARGO_TARGET_DIR/release/barbican.exe`). Output goes to `target/mockshot/` (`--out`):
`<screen>-mock.png`, `-app.png`, `-diff.png`, `-composite.png` (mock | app | diff, probe marks
on the app) and `report.md`. Exit code 1 when any probe fails.

The app runs with `BARBICAN_AUTOMATION=1 BARBICAN_DEMO=1` on profile `mockshot`, port 8893
(`--port`), with APPDATA, LOCALAPPDATA, TEMP and the WebView2 folder under `--out/runtime`: never
the real profile. It starts with SW_SHOWNOACTIVATE and is a background window; a watcher logs
any moment it owns the foreground window, with the command then running ("came to the front"
in the report). Each screen gets a fresh process: `resize 1280 800`, `theme`, then `steps`.

## Probe files

    mock = "mail-3pane"          # docs/mockups/<mock>.html
    theme = "dark"               # the mock's theme, the app's theme and the token set
    steps = ["open 0"]           # automation commands; "sleep N" waits

    [[probe]]
    id = "A1.page-left"   pkg = "A1"
    kind = "color"        at = [700, 600]   token = "--page"   tol = 3

Colours are a `token` (resolved from the rendered mockup for that theme, `tokens.json`) or a
`hex`. Kinds:

- `color` / `not-color`: the pixel at `at`, ±`tol` per channel.
- `edge`: along `axis` from `from` to `to` on `line` (or across `band = [a, b]`), the first
  position with ink (more than `delta`, default 24, off `bg` or the first pixel), or with
  `token`/`hex` the first pixel of that colour (±`ctol`). Pass when within `expect` ±`tol`.
- `pitch`: median distance between ink-run starts along the axis (row pitch).
- `span`: length of the run of the colour at `at` (or `token`) along the axis (heights, widths).
- `ink-height`: height of the ink in `rect` (text size by cap height).
- `absent` / `present`: count of pixels of a colour in `rect`, `max` / `min`.

A probe that fails on the mock is reported as a bad probe: fix the probe, not the app. The demo
text differs from the mock's, so geometry and colour decide, not content.
