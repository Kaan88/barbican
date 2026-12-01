"""measure: ink positions of the same band in a mock picture and an app picture, side by side.

    python tools/mockshot/measure.py OUT SCREEN NAME x0 y0 x1 y1 [ay0 ay1] ...

Each band is `NAME x0 y0 x1 y1` (the mock's rows; the app's rows are the same unless `ay0 ay1`
follow after `@`: `NAME x0 y0 x1 y1 @ ay0 ay1`). Prints the x runs of ink (gap 6) and the ink's
top and bottom of both pictures, and the differences over 1 px.
"""
import sys
from PIL import Image


def runs(im, x0, y0, x1, y1, d=45, gap=6):
    bg = im.getpixel((x0, y0))
    def ink(x, y): return max(abs(a - b) for a, b in zip(im.getpixel((x, y)), bg)) > d
    cols = [x for x in range(x0, x1) if any(ink(x, y) for y in range(y0, y1))]
    rows = [y for y in range(y0, y1) if any(ink(x, y) for x in range(x0, x1))]
    out, s, p = [], None, None
    for x in cols:
        if s is None: s = p = x
        elif x - p > gap: out.append((s, p)); s = p = x
        else: p = x
    if s is not None: out.append((s, p))
    return out, ((rows[0], rows[-1]) if rows else None)


def main(argv):
    out, screen = argv[0], argv[1]
    mock = Image.open(f"{out}/{screen}-mock.png").convert("RGB")
    app = Image.open(f"{out}/{screen}-app.png").convert("RGB")
    i = 2
    while i < len(argv):
        name = argv[i]; x0, y0, x1, y1 = map(int, argv[i + 1:i + 5]); i += 5
        ay0, ay1 = y0, y1
        if i < len(argv) and argv[i] == "@":
            ay0, ay1 = int(argv[i + 1]), int(argv[i + 2]); i += 3
        (mr, mv), (ar, av) = runs(mock, x0, y0, x1, y1), runs(app, x0, ay0, x1, ay1)
        print(f"{name}: mock x {mr} y {mv} | app x {ar} y {av}")
        if len(mr) == len(ar):
            d = [(a[0] - m[0], a[1] - m[1]) for m, a in zip(mr, ar)]
            print("   dx(start,end):", d, " dy(top,bottom):", (av[0] - mv[0], av[1] - mv[1]) if mv and av else None)


if __name__ == "__main__":
    main(sys.argv[1:])
