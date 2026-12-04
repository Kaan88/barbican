# flicker: frame-by-frame capture of mdmail's animations (v32-flicker)

Records the same moments twice, on one clock (QueryPerformanceCounter), and finds frames where
pixels go somewhere and come back:

* **in-app**: the automation channel's `rec start DIR` / `rec stop` / `rec mark TEXT`
  (`src/ui/framerec.rs`, automation runs only) writes every frame the window draws, the whole
  bitmap as presented, as `app/f00000.png`, with its damage and draw calls in `frames.csv` and the
  commands and input events in `events.csv`;
* **outside**: Windows Graphics Capture of the window (`windows-capture`) writes every frame DWM
  composes for it, WebView2 children and the compositor's own doing included, as
  `wgc/w00000.png` and `wgc.csv`.

The app is mdmail's demo (`MDMAIL_DEMO=mockups` or `mockups-html`) in automation mode, started by
`tools/mockshot`'s `App`: a background window that never takes the focus, a throwaway profile
under OUT. Pages are driven over CDP (real right-clicks in them), the rest with `hover`, `rclick`,
`key` and the like.

    python tools/flicker/flicker.py EXE OUT [case ...] [--theme light|dark]
    python tools/flicker/flicker.py --list
    python tools/flicker/analyze.py OUT/<theme>/<case> [--t 12] [--minpx 30] [--seq app|wgc|both]
    python tools/flicker/summary.py OUT

`analyze.py` flags an **excursion**: a run of 1..3 frames whose pixels lie outside the range of
the frame before and the frame after by more than `--t` levels. A fade or a slide is monotonic and
is not one; a flash of an old frame, a layer missing for a frame or a step backwards is. Each flag
gets `evidence/<case>-<seq>-fNNNNN-seq.png` (before | run | after, cropped) and `-diffx4.png`
(|run - before| x4), and a line in `report.md` with the events around it. A flag is a candidate:
a hover passing a row in a fast move, a toast sliding in and a selection changing colour are
excursions too.

`theme-repeat`, `theme-card` and `theme-files` (v32-flicker2) switch light -> dark and back with a
page open (the reader's, a conversation card's, a Files preview), each switch its own recording
(`<surface>-to-dark-K`, `-to-light-K`, `FLICKER_TRIALS`, default 6).

`web-splitters`, `web-sidebar`, `web-assistant` and `web-card-scroll` exercise reader and card slot
changes. Each step is a separate recording (`FLICKER_TRIALS`, default 6). `slots.json` records the
reader probe and native child rectangles before and after the step, including which children stayed
visible. Compare the part of each old slot outside the new slots with the final parent frame.

`park-restyle` switches theme as a body menu fades out and immediately opens a second menu.
`park-restyle-return` verifies the first menu is closed and the page is still parked, then switches
theme and lets the page return by itself. Both alternate from the starting theme.

`MDMAIL_FLICKER_NO_PRIME=1` (automation runs only) disables the GDI primer for Files and the
exposed reader or card strip during Assistant opening and resizing, sidebar dragging, and
conversation scrolling. Use the same switch for reader and card A/B on earlier executables.

What the in-app recording cannot see: the frosted chrome under Mica is keyed only while the window
has the focus, and a background test window never does. The Settings hover fix is shown by
`a_nav_hover_over_frosted_chrome_fades_without_a_step` instead, which draws the row with the
toolkit's painter, keys it as the host's present does and lays it over a Mica colour as DWM does
(`MDMAIL_FLICKER_OUT=<dir> cargo test frosted` writes its frames).

Needs Python 3.11+, numpy, opencv-python, Pillow, websockets, windows-capture.
