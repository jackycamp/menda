#!/usr/bin/env python3
"""An outdated daemon must not trap a draft in a pending Save."""

import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading

sys.dont_write_bytecode = True
from production_terminal import Terminal


def main():
    with tempfile.TemporaryDirectory(prefix="menda-connection-", dir="/tmp") as directory:
        root = Path(directory)
        (root / "home").mkdir()
        repo, data = root / "repo", root / "data"
        repo.mkdir()
        data.mkdir(mode=0o700)
        run = data / "run"
        run.mkdir(mode=0o700)
        subprocess.run(["git", "init", "--quiet", str(repo)], check=True)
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
                    response = dict(version=3, request_id=request["request_id"],
                                    kind="error", code="protocol", message="requires version 3")
                    stream.sendall((json.dumps(response) + "\n").encode())

        server = threading.Thread(target=old_daemon)
        server.start()
        terminal = Terminal(root, repo, data)
        try:
            terminal.wait(lambda s: "incompatible daemon protocol" in s, "outdated daemon warning")
            terminal.send("n")
            terminal.wait(lambda s: "New Todo" in s, "new task form")
            terminal.send(str(repo) + "\tPreserved draft\tObjective\t")
            terminal.send(b"\x13")
            terminal.wait(lambda s: "Cannot save while disconnected" in s, "actionable Save error")
            terminal.send("Editable after failed Save")
            terminal.wait(lambda s: "Editable after failed Save" in s, "editable draft")
            stop.set()
            server.join(timeout=5)
            assert not server.is_alive(), "fixture did not stop"
            listener.close()
            os.unlink(address)
            terminal.wait(lambda s: "Menda | Connected" in s, "automatic reconnect")
            terminal.send(b"\x13")
            terminal.wait(lambda s: "Preserved draft" in s and "New Todo" not in s, "saved draft after reconnect")
            terminal.quit("q")
            print("Connection PTY passed: incompatible daemon, editable failed Save, reconnect, saved retained draft")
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
    main()
