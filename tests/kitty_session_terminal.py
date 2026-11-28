#!/usr/bin/env python3
"""Test the Kitty launch gate and saved-session reuse without a real provider."""

import json
import os
from pathlib import Path
import socket
import sys
import tempfile
import time
from unittest.mock import patch

from kitty_territories_terminal import initialize_repo
from production_terminal import Terminal


SESSION_ID = "01900000-0000-7000-8000-000000000002"


def executable(path, script):
    path.write_text(f"#!{sys.executable}\n" + script)
    path.chmod(0o700)


def main():
    with tempfile.TemporaryDirectory(prefix="menda-session-", dir="/tmp") as tmp:
        root = Path(tmp)
        repo, data, binaries = root / "repo", root / "data", root / "bin"
        initialize_repo(repo)
        data.mkdir(mode=0o700)
        binaries.mkdir()
        (root / "home").mkdir()
        executable(binaries / "kitten", f"""
from pathlib import Path
import json
import sys

root = Path({str(root)!r})
args = sys.argv[1:]
with (root / "kitten.log").open("a") as log:
    log.write(json.dumps(args) + "\\n")
if not (root / "enabled").exists():
    sys.stderr.write("Remote control is disabled\\n")
    sys.exit(1)
if args[:2] == ["@", "focus-window"] and not (root / "window").exists():
    sys.stderr.write("No matching windows\\n")
    sys.exit(1)
if args[:2] == ["@", "launch"]:
    (root / "window").touch()
    print("2")
""")
        executable(binaries / "codex", f"""
from pathlib import Path
import json
import sys

root = Path({str(root)!r})
with (root / "codex.log").open("a") as log:
    log.write("start\\n")
for line in sys.stdin:
    message = json.loads(line)
    method = message["method"]
    if method == "initialized":
        continue
    response = {{}}
    if method == "thread/start":
        assert message["params"]["sandbox"] == "read-only"
        assert Path(message["params"]["cwd"]).resolve() == (root / "repo").resolve()
        response = {{"thread": {{"id": {SESSION_ID!r}}}}}
    else:
        assert method in ("initialize", "thread/inject_items")
    print(json.dumps({{"id": message["id"], "result": response}}), flush=True)
""")

        address = data / "run/menda.sock"

        def ipc(kind, **payload):
            request = dict(version=8, request_id=f"kitty-session-{time.monotonic_ns()}",
                           kind=kind, **payload)
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(5)
                stream.connect(str(address))
                stream.sendall((json.dumps(request) + "\n").encode())
                response = json.loads(stream.makefile("rb").readline())
                assert response["kind"] != "error", response
                return response

        with patch.dict(os.environ, {"PATH": f"{binaries}:{os.environ['PATH']}"}):
            terminal = Terminal(root, repo, data, term_name="xterm-kitty",
                                kitty_graphics=True, initial_size=(110, 38))
        try:
            terminal.wait(lambda text: "Press p" in text, "connected map")
            task = ipc("create_todo", draft=dict(repo_path=str(repo), title="Investigate an index",
                                                objective="Read the index code."))["change"]["todo"]
            terminal.wait(lambda text: "REPO" in text, "saved task territory")
            start = b"\x1b[111;2:1u"
            terminal.send(start)
            terminal.wait(lambda text: "Kitty remote control is disabled" in text
                          and "No new session created" in text, "preflight refused by Kitty")
            assert not (root / "codex.log").exists()
            assert ipc("get_main_session", id=task["id"])["session_id"] is None

            (root / "enabled").touch()
            terminal.send(start)
            terminal.wait(lambda text: "Main session opened in Kitty" in text, "saved session opened")
            assert ipc("get_main_session", id=task["id"])["session_id"] == SESSION_ID
            commands = [json.loads(line) for line in (root / "kitten.log").read_text().splitlines()]
            launch, = [args for args in commands if args[:2] == ["@", "launch"]]
            assert "--type=os-window" in launch
            assert str(repo.resolve()) in launch
            assert launch[launch.index("resume") + 1] == SESSION_ID
            assert "read-only" in launch

            # Reopen the same saved session rather than creating or launching again.
            previous_count = len(commands)
            terminal.send("o")
            deadline = time.monotonic() + 5
            while len(commands) == previous_count and time.monotonic() < deadline:
                terminal.drain(.12)
                commands = [json.loads(line) for line in (root / "kitten.log").read_text().splitlines()]
            assert len(commands) == previous_count + 1
            assert [args for args in commands if args[:2] == ["@", "launch"]] == [launch]
            assert commands[-1] == ["@", "focus-window", "--match", f"var:menda_session={SESSION_ID}"]
            assert (root / "codex.log").read_text() == "start\n"
            terminal.quit("q")
        finally:
            terminal.close()
            if address.exists():
                ipc("shutdown")
    print("Kitty session PTY passed: disabled control, no premature session, launch and reuse")


if __name__ == "__main__":
    main()
