"""Drive a Barbican started with BARBICAN_AUTOMATION=1 (headless).
Usage: python tools/auto.py [--port N] "cache" "notes" "tray quit" ...
"""
import socket, sys, time

args = sys.argv[1:]
port = 8792
if len(args) >= 2 and args[0] == "--port":
    port = int(args[1]); args = args[2:]
s = socket.create_connection(("127.0.0.1", port), timeout=20)
f = s.makefile("rw", encoding="utf8")
for c in args:
    if c.startswith("sleep "):
        time.sleep(float(c.split()[1])); continue
    f.write(c + "\n"); f.flush()
    print(c, "->", f.readline().strip())
