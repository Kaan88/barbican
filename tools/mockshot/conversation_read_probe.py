"""Check read marks while scrolling six unread cards on a private desktop."""
import argparse
import json
from pathlib import Path
import time

from catchup_probe import wait_for
from mockshot import App, free_port


DELAY = 3.0


def message(name, day, mailbox="inbox", lines=26):
    return {
        "id": name, "threadId": "read-mark-fixture", "subject": "Conversation visibility fixture",
        "receivedAt": f"2026-11-{day:02d}T10:00:00Z", "keywords": {},
        "mailboxIds": {f"a0-{mailbox}": True},
        "from": [{"name": name, "email": "sender@example.test"}],
        "to": [{"email": "reader@example.test"}],
        "preview": "A plain-text card with enough lines to scroll.",
        "textBody": [{"partId": "body", "type": "text/plain"}],
        "bodyValues": {"body": {"value": "\n".join(f"{name} — line {i + 1:02d}" for i in range(lines))}},
    }


def run(exe, out, theme):
    out.mkdir(parents=True, exist_ok=True)
    app = App(exe, out, free_port(8893), "conversation-visibility", "mockups", private_desktop=True)

    def send(command):
        result = app.send(command)
        assert not result.startswith(("usage", "error", "refused", "no ", "timeout")), (command, result)
        return result

    def reader():
        return json.loads(send("reader"))

    def conversation():
        return reader()["conv"]

    def read_ids(conv):
        return {card["id"] for card in conv["cards"] if not card["unread"]}

    def load_thread(messages, row):
        fixture = out / "thread.json"
        fixture.write_text(json.dumps(messages), encoding="utf-8")
        send(f"reader-pref thread-from {fixture}")
        send(f"open {row}")

    def wheel(delta):
        x, y, w, h = conversation()["viewport"]
        send(f"wheel {x + w / 2} {y + h / 2} 0 {delta}")
        time.sleep(0.22)
        return conversation()

    def dwell(conv):
        visible = {card["id"] for card in conv["cards"] if card["visible_unread"]}
        if not visible:
            return conv
        before = read_ids(conv)
        # No polling during the delay. The viewport's own timer must wake the reader.
        time.sleep(DELAY + 0.2)
        after = conversation()
        assert read_ids(after) - before == visible, (visible, conv, after)
        return after

    def shot(name):
        send(f"screenshot {out / (name + '.png')}")

    try:
        send("resize 1280 800")
        send(f"theme {theme}")
        send("settings open")
        send("settings tab reading")
        send("settings set markAsReadDelay 1")
        send("settings close")

        load_thread([message(f"Unread card {i + 1}", i + 1) for i in range(6)], 1)
        initial = wait_for(conversation, lambda c: c and any(k["visible_unread"] for k in c["cards"]))
        assert len(initial["cards"]) == 6 and not read_ids(initial), initial
        assert initial["cards"][-1]["main"] and not initial["cards"][-1]["visible_unread"], initial

        # Keep one unread card collapsed while scrolling across its row.
        collapsed = initial["cards"][3]["id"]
        send("thread 3")
        time.sleep(0.25)
        current = dwell(conversation())
        assert 0 < len(read_ids(current)) < 6 and collapsed not in read_ids(current), current
        assert current["cards"][-1]["unread"], current
        shot("offscreen-cards-still-unread")

        for _ in range(12):
            current = dwell(wheel(-380))
            if len(read_ids(current)) == 5:
                break
        assert {c["id"] for c in current["cards"] if c["unread"]} == {collapsed}, current
        assert not current["cards"][3]["open"], current

        send("thread 3")
        for _ in range(12):
            current = wheel(300)
            if current["cards"][3]["visible_unread"]:
                break
        assert current["cards"][3]["visible_unread"], current
        current = dwell(current)
        assert len(read_ids(current)) == 6, current
        shot("all-six-cards-read-after-viewing")

        load_thread([
            message("Trash fixture A", 21, "trash", 10),
            message("Trash fixture B", 22, "trash", 10),
            message("Inbox fixture", 20, lines=48),
        ], 2)
        wait_for(reader, lambda r: r["hidden_cards"] == "2 messages in Trash")
        send("thread show-hidden")
        current = wait_for(conversation, lambda c: c and len(c["cards"]) == 3)
        assert all(k["unread"] and not k["open"] for k in current["cards"][1:]), current
        current = dwell(wheel(-1800))
        _, top, _, height = current["viewport"]
        for card in current["cards"][1:]:
            assert card["screen"][1] > top and card["screen"][0] < top + height, current
            assert card["unread"] and not card["open"], current
        shot("revealed-trash-cards-still-unread")

        send("thread 1")
        expanded = wait_for(conversation, lambda c: c["cards"][1]["visible_unread"])
        assert expanded["cards"][1]["unread"], expanded
        marked = dwell(expanded)
        assert not marked["cards"][1]["unread"] and marked["cards"][2]["unread"], marked
        shot("expanded-trash-card-marked-read")

        shell = json.loads(send("shell"))
        assert shell["background"] and not shell["focused"] and not app.foreground, shell
    finally:
        app.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--theme", choices=("light", "dark"), action="append")
    args = parser.parse_args()
    for theme in args.theme or ("light", "dark"):
        run(args.exe.resolve(), args.out.resolve() / theme, theme)
        print(f"{theme}: six unread cards, delayed scrolling, and revealed Trash cards passed")
