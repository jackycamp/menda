#!/usr/bin/env python3
"""Opt-in Unix PTY smoke test. Run after cargo build --bins."""

from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True
from production_terminal import Terminal


def smoke(exit_key):
    with tempfile.TemporaryDirectory(prefix="menda-demo-smoke-", dir="/tmp") as directory:
        root = Path(directory)
        terminal = Terminal(root, root, None, demo=True)
        try:
            terminal.wait(lambda screen: "Demo" in screen and "Todo" in screen, "demo board")
            terminal.send("n")
            terminal.wait(lambda screen: "New Todo" in screen, "new task modal")
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "Repository path is required" in screen, "required fields")
            for text in ("/demo/repo", "\tSmoke title", "\tSmoke objective", "\tWorks"):
                terminal.send(text)
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "New Todo" not in screen and "Smoke title" in screen, "saved demo Todo")
            terminal.send("e\t edited")
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "Edit Todo" not in screen and "Smoke title edited" in screen, "edited demo Todo")
            terminal.send("\r")
            terminal.wait(lambda screen: "Demo details" in screen, "Todo details")
            terminal.send(b"\x1b")
            terminal.send("\t\t\t\r")
            terminal.wait(lambda screen: "Demo details" in screen and "Add greeting function" in screen, "running fixture details")
            terminal.send(b"\x1b")
            terminal.send("\t\tr")
            terminal.wait(lambda screen: "Demo review" in screen, "fixture review")
            terminal.send(b"\x1b[6~")
            terminal.resize(40, 15)
            terminal.wait(lambda screen: "Demo" in screen, "narrow rendering")
            terminal.send(b"\x1b")
            terminal.send("\t")
            terminal.send("d")
            terminal.wait(lambda screen: "Delete task?" in screen, "demo delete confirmation")
            terminal.send("y")
            terminal.wait(lambda screen: "Delete task?" not in screen and "Demo review" not in screen, "deleted demo Todo")
            terminal.quit(exit_key)
            assert list(root.iterdir()) == [], "demo created application files"
        finally:
            terminal.close()


if __name__ == "__main__":
    for key in (b"q", b"\x03"):
        smoke(key)
    print("PTY smoke passed: create/edit/delete, details, review, resize, q/Ctrl-C, terminal restoration, no files")
