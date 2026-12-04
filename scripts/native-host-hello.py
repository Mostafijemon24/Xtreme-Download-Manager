#!/usr/bin/env python3
"""Speak to an installed XDM the way a browser does and check the answer.

Usage: native-host-hello.py <path to the xdm program>

The browser starts the program with the extension's origin as its argument and exchanges
length-prefixed JSON on stdin/stdout. With XDM closed and "autostart" off, the program must
answer the greeting itself and say that the app isn't running.
"""
import json
import struct
import subprocess
import sys

ORIGIN = "chrome-extension://eoegleljilhhmnfbbibbjeekkfomplfa/"


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    msg = json.dumps({"type": "hello", "browser": "chrome", "extension_version": "1.0.0"}).encode()
    p = subprocess.Popen([sys.argv[1], ORIGIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        p.stdin.write(struct.pack("=I", len(msg)) + msg)
        p.stdin.flush()
        head = p.stdout.read(4)
        if len(head) != 4:
            print(f"FAIL  no answer from {sys.argv[1]} (it ended with code {p.poll()})")
            return 1
        reply = json.loads(p.stdout.read(struct.unpack("=I", head)[0]))
        p.stdin.close()
        p.wait(timeout=15)
    finally:
        if p.poll() is None:
            p.kill()
    if reply.get("type") != "hello_ack" or reply.get("app_running") is not False:
        print(f"FAIL  unexpected answer: {reply}")
        return 1
    print(f"ok       the installed native host answers a browser greeting: {reply['type']}, app version {reply.get('app_version')}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
