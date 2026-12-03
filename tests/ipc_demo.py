#!/usr/bin/env python3
"""Demonstrate task 02 using only script-owned temporary application data."""

import json
from pathlib import Path
import re
import subprocess
import tempfile
import time

REPO = Path(__file__).resolve().parents[1]
BINARY = REPO / "target/debug/menda"
PROTOCOL = int(re.search(
    r"VERSION\s*:\s*u32\s*=\s*(\d+)",
    (REPO / "src/ipc/protocol.rs").read_text(),
).group(1))


def main():
    with tempfile.TemporaryDirectory(prefix="menda-ipc-", dir="/tmp") as directory:
        root = Path(directory)
        root.chmod(0o700)
        socket = root / "run/menda.sock"

        def call(kind, request_id, **fields):
            request = dict(version=PROTOCOL, request_id=request_id, kind=kind, **fields)
            result = subprocess.run(
                [str(BINARY), "--data-dir", str(root), "ipc"],
                input=json.dumps(request) + "\n", text=True,
                capture_output=True, timeout=15, check=True,
            )
            return json.loads(result.stdout)

        def stop():
            call("shutdown", "stop")
            deadline = time.monotonic() + 5
            while socket.exists():
                if time.monotonic() > deadline:
                    raise RuntimeError("daemon did not finish shutting down")
                time.sleep(0.02)

        try:
            print("Isolated Todo IPC demonstration; read-only repository discovery, no agents.")
            repo=root / "repo"
            repo.mkdir()
            subprocess.run(["git","-C",str(repo),"init","--quiet","--initial-branch=main"],check=True)
            subprocess.run(["git","-C",str(repo),"-c","user.name=Fixture","-c","user.email=fixture@example.invalid", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false","commit","--quiet","--allow-empty","-m","Initial"],check=True)
            draft = dict(repo_path=str(repo), title="Add greeting",
                         objective="Add a greeting function and a test", acceptance="The test passes")
            saved = call("create_todo", "create", draft=draft)
            todo_id = saved["change"]["todo"]["id"]
            assert call("create_todo", "create", draft=draft) == saved
            assert call("get_todo", "get", id=todo_id)["todo"] == saved["change"]["todo"]
            draft["title"] = "Add and verify greeting"
            edited = call("update_todo", "edit", id=todo_id, expected_revision=1, draft=draft)
            before = call("snapshot", "snapshot")
            stop()
            after = call("snapshot", "reconnect")  # Automatically starts another daemon.
            assert before == dict(after, request_id="snapshot")
            assert after["todos"] == [edited["change"]["todo"]]
            assert after["todos"][0]["status"] == "todo"
            assert after["cursor"]["sequence"] == 2
            print(f"Saved and edited Todo {todo_id}; retry created no duplicate.")
            print("Reconnected after daemon restart: same record, revision 2, cursor 2, status Todo.")
            print("All checks passed. Shutting down and removing script-owned data.")
        finally:
            if socket.exists():
                stop()


if __name__ == "__main__":
    main()
