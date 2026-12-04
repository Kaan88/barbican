"""Replay prepared messages from a loopback Stalwart import on the private desktop."""
import argparse
import json
import time
from pathlib import Path

from mockshot import App, free_port
from PIL import Image


def run(exe, fixtures, out, theme, baseline):
    out.mkdir(parents=True, exist_ok=True)
    app = App(exe, out, free_port(8893), "htmlcard", "mockups", private_desktop=True)

    def send(command):
        reply = app.send(command)
        assert not reply.startswith(("error", "unknown", "usage", "timeout", "refused", "no ")), (command, reply)
        return reply

    def wait_for(check):
        for _ in range(150):
            reader = json.loads(send("reader"))
            if check(reader):
                return reader
            time.sleep(0.1)
        raise AssertionError(reader)

    def capture(name):
        path = out / f"{name}.png"
        assert send(f"screenshot {path}").startswith("ok") and path.exists()
        return path

    def signature_in(path, top, bottom):
        with Image.open(path) as image:
            for y in range(max(85, int(top)), min(800, int(bottom))):
                if all(max(abs(a - b) for a, b in zip(image.getpixel((x, y))[:3], (180, 87, 56))) <= 8
                       for x in range(770, 830, 10)):
                    return True
        return False

    def owners(reader):
        return {p["owner"] for p in reader["conv"]["pages"] if p["owner"] is not None}

    try:
        send("resize 1280 800")
        send(f"theme {theme}")
        for size in (1, 2, 4, 8):
            send(f"reader-pref thread-from {fixtures / f'thread-{size}.json'}")
            send("open 0")
            wait_for(lambda r: r["html"] and r["web"]["revealed"] > 0 and not r["web"]["waiting"]
                     and (r["conv"] is None if size == 1 else len(r["conv"]["cards"]) == size))
            if size == 1:
                assert signature_in(capture("single-reader"), 85, 700)
                continue
            send("thread all")
            ready = wait_for(lambda r: len(owners(r)) == min(size - 1, 6)
                             and all(c["body"] in ("page", "text") for c in r["conv"]["cards"] if not c["main"]))
            assert ready["conv"]["page_error"] is None
            by_id = {c["id"]: c for c in ready["conv"]["cards"] if not c["main"]}
            assert all(c["body"] == ("page" if i in owners(ready) else "text") for i, c in by_id.items())
            if size < 8:
                send("thread key p")
                time.sleep(0.6)
                capture(f"thread-{size}")
                continue
            waiting, = [i for i, c in by_id.items() if c["body"] == "text"]
            waiting_index = next(i for i, c in enumerate(ready["conv"]["cards"]) if c["id"] == waiting)
            def waiting_capture(name, html):
                focus = json.loads(send("reader"))["conv"]["focus"]
                if focus == size - 1:
                    send("thread key p")
                    focus -= 1
                for _ in range(size - 1 - focus):
                    send("thread key n")
                time.sleep(0.8)
                current = json.loads(send("reader"))
                card = current["conv"]["cards"][waiting_index]
                top = card["screen"][1]
                bottom = current["conv"]["cards"][waiting_index + 1]["screen"][0]
                assert 85 <= top < bottom <= 800, (top, bottom)
                assert signature_in(capture(name), top, bottom) == html, card

            waiting_capture("thread-8-pool-full", False)
            pool = owners(ready)
            closed_index = next(i for i, c in enumerate(ready["conv"]["cards"]) if c["id"] in pool)
            closed = ready["conv"]["cards"][closed_index]["id"]
            send(f"thread {closed_index}")
            expected = pool - {closed}
            if not baseline:
                expected.add(waiting)
            after = wait_for(lambda r: owners(r) == expected)
            assert after["conv"]["cards"][waiting_index]["open"]
            assert after["conv"]["cards"][waiting_index]["body"] == ("text" if baseline else "page")
            waiting_capture("thread-8-page-freed", not baseline)
        shell = json.loads(send("shell"))
        assert shell["background"] and not shell["focused"] and not app.foreground, shell
    finally:
        app.close()
    print(f"{theme}: single reader, 2 and 4 HTML messages, 8-message pool {'left a card in text' if baseline else 'reused the freed page'}")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("exe", type=Path)
    cli.add_argument("fixtures", type=Path, help="directory with prepared thread-1/2/4/8.json arrays")
    cli.add_argument("out", type=Path)
    cli.add_argument("--baseline", action="store_true")
    args = cli.parse_args()
    for theme in ("light", "dark"):
        run(args.exe.resolve(), args.fixtures.resolve(), args.out.resolve() / theme, theme, args.baseline)
