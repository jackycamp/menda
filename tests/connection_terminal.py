#!/usr/bin/env python3
"""An outdated daemon must not trap a draft in a pending Save."""

import json
import os
from pathlib import Path
import socket
import sys
import tempfile
import threading
import time

sys.dont_write_bytecode = True
from kitty_territories_terminal import initialize_repo
from production_terminal import Terminal


def check(kitty):
    with tempfile.TemporaryDirectory(prefix="menda-connection-", dir="/tmp") as directory:
        root = Path(directory)
        (root / "home").mkdir()
        repo, data = root / "repo", root / "data"
        initialize_repo(repo)
        data.mkdir(mode=0o700)
        run = data / "run"
        run.mkdir(mode=0o700)
        address = str(run / "menda.sock")
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(address)
        listener.listen()
        listener.settimeout(0.1)
        stop = threading.Event()

        def old_daemon():
            while not stop.is_set():
                try:
                    stream, _ = listener.accept()
                except socket.timeout:
                    continue
                with stream:
                    stream.settimeout(5)
                    request = json.loads(stream.makefile("rb").readline())
                    response = dict(version=7, request_id=request["request_id"],
                                    kind="error", code="protocol", message="requires version 7")
                    stream.sendall((json.dumps(response) + "\n").encode())

        server = threading.Thread(target=old_daemon)
        server.start()
        terminal = Terminal(root, repo, data, kitty_graphics=kitty, capture_ansi=kitty,
                            term_name="xterm-kitty" if kitty else "xterm-256color")
        try:
            terminal.wait(lambda s: "incompatible daemon protocol" in s, "outdated daemon warning")
            if kitty:
                terminal.send("p")
                terminal.wait(lambda s: "New project" in s, "new project form")
                assert b"\x1b[=3u" in terminal.ansi
                terminal.send(b"\t\x1b[57441;2:1u")
                terminal.send("Noli & Café!\x7f")
                terminal.wait(lambda s: "Name: Noli & Café_" in s, "literal text and backspace")
                terminal.send(b"\x1b[115;5u")
                terminal.wait(lambda s: "Restart mendad" in s and "daemon 7" in s,
                              "actionable Save error")
                terminal.send("-draft")
                terminal.wait(lambda s: "Noli & Café-draft" in s, "editable project draft")
            else:
                terminal.send("n")
                terminal.wait(lambda s: "New Todo" in s, "new task form")
                terminal.send(str(repo) + "\tPreserved draft\tObjective\t")
                terminal.send(b"\x13")
                terminal.wait(lambda s: "Cannot save while disconnected" in s, "actionable Save error")
                terminal.send("Editable after failed Save")
                terminal.wait(lambda s: "Editable after failed Save" in s, "editable draft")
            assert not (run / "mendad.pid").exists(), "must not start another daemon"
            stop.set()
            server.join(timeout=5)
            assert not server.is_alive(), "fixture did not stop"
            listener.close()
            os.unlink(address)
            if kitty:
                deadline = time.monotonic() + 6
                while not os.path.exists(address) and time.monotonic() < deadline:
                    terminal.drain(.2)
                assert os.path.exists(address), "the new daemon did not start"
                for _ in range(12):
                    terminal.send(b"\x13")
                    if "Saving..." in terminal.screen() or "Project saved." in terminal.screen():
                        break
                    terminal.drain(.15)
                terminal.wait(lambda s: "Project saved." in s, "save the retained project on reconnect")
                assert b"\x1b[=11u" in terminal.ansi
                with socket.socket(socket.AF_UNIX) as stream:
                    stream.connect(address)
                    stream.sendall(b'{"version":8,"request_id":"check-created","kind":"list_projects"}\n')
                    reply = json.loads(stream.makefile("rb").readline())
                    assert [p["name"] for p in reply["projects"]] == ["Noli & Café-draft"]
            else:
                terminal.wait(lambda s: "Menda | Connected" in s, "automatic reconnect")
                terminal.send(b"\x13")
                terminal.wait(lambda s: "Preserved draft" in s and "New Todo" not in s, "saved draft after reconnect")
            terminal.quit("q")
            print(f"{'Kitty' if kitty else 'Text'} connection PTY passed")
        finally:
            stop.set()
            server.join(timeout=5)
            listener.close()
            terminal.close()
            if (run / "mendad.pid").exists():
                with socket.socket(socket.AF_UNIX) as stream:
                    stream.connect(address)
                    stream.sendall(b'{"version":8,"request_id":"connection-test-stop","kind":"shutdown"}\n')
                    stream.makefile("rb").readline()


if __name__ == "__main__":
    check(False)
    check(True)
