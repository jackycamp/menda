#!/usr/bin/env python3
"""Minimal task graph interactions in an isolated, provider-free demo."""
from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True
from production_terminal import Terminal


def main():
    with tempfile.TemporaryDirectory(prefix="menda-graph-ui-", dir="/tmp") as directory:
        root = Path(directory)
        terminal = Terminal(root, root, None, demo=True)
        try:
            terminal.wait(lambda screen: "Demo" in screen and "Surveyor" in screen, "demo board")
            terminal.send("\t\t\r")
            terminal.wait(lambda screen: "Demo details" in screen and "Results:" in screen, "task graph modal")
            for label in ("Add greeting function", "Running", "Plan", "Implement", "Open", "PR: —", "Branch: —"):
                assert label in terminal.screen(), label
            for removed in ("stdout", "Current pass", "Execution history", "Transcript"):
                assert removed not in terminal.screen(), removed
            terminal.send(b"\x1b[B")
            terminal.send("o[]/")
            terminal.wait(lambda screen: "Results:" in screen and "Open" in screen, "minimal keyboard interaction")
            terminal.resize(80, 24)
            terminal.wait(lambda screen: "Results:" in screen and "Branch: —" in screen, "compact task graph")
            terminal.send(b"\x1b")
            terminal.send("\r")
            terminal.wait(lambda screen: "Add greeting function" in screen and "Results:" in screen, "same task after return")
            terminal.quit()
            assert list(root.iterdir()) == [], "demo must not create application files"
            print("Task graph PTY passed: modal, actual fixture nodes, minimal results, keyboard navigation, resize, disabled Open, retained selection")
        finally:
            terminal.close()


if __name__ == "__main__":
    main()
