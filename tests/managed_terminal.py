#!/usr/bin/env python3
"""Task 05 acceptance in disposable repositories and isolated application storage."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from production_terminal import Terminal


def main():
    with tempfile.TemporaryDirectory(prefix="menda-managed-", dir="/tmp") as directory:
        root = Path(directory)
        (root / "home").mkdir()
        repo, data = root / "repo", root / "data"
        repo.mkdir()
        data.mkdir(mode=0o700)

        def git(*args):
            return subprocess.check_output(["git", "-C", str(repo), *args])

        git("init", "--quiet", "--initial-branch=main")
        (repo / "tracked").write_text("base\n")
        git("add", "tracked")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
            "commit", "--quiet", "-m", "Base")
        base = git("rev-parse", "HEAD").decode().strip()
        (repo / "tracked").write_text("staged\n")
        git("add", "tracked")
        (repo / "tracked").write_text("unstaged\n")
        (repo / "untracked").write_text("private\n")
        source_status = git("status", "--porcelain=v1", "-z")
        source_index = (repo / ".git/index").read_bytes()
        source_refs = git("for-each-ref")
        trap = root / "provider-trap"
        marker = root / "provider-invoked"
        trap.write_text(f"#!/bin/sh\ntouch '{marker}'\nexit 1\n")
        trap.chmod(0o700)
        (data / "menda.conf").write_text(
            f'worktree_directory "{data / "worktrees"}"\n'
            f'agent codex command "{trap}"\nagent claude command "{trap}"\n')
        terminals = []

        def call(kind, request_id=None, **fields):
            request = dict(version=4, request_id=request_id or f"check-{time.monotonic_ns()}", kind=kind, **fields)
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(15)
                stream.connect(str(data / "run/menda.sock"))
                stream.sendall((json.dumps(request) + "\n").encode())
                return json.loads(stream.makefile("rb").readline())

        def launch():
            terminal = Terminal(root, repo, data)
            terminals.append(terminal)
            terminal.wait(lambda screen: "Menda | Connected" in screen, "connected")
            return terminal

        try:
            terminal = launch()
            terminal.send("n")
            terminal.wait(lambda screen: "New Todo" in screen, "create dialog")
            terminal.send(str(repo) + "\tManaged greeting\tAdd a greeting\tTest passes")
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "Managed greeting" in screen and "New Todo" not in screen, "saved Todo")
            task = call("list_todos")["todos"][0]
            assert task["status"] == "todo" and "managed" not in task
            assert git("for-each-ref") == source_refs
            terminal.send("s")
            terminal.wait(lambda screen: "MANAGED WORKSPACE" in screen, "explicit Start confirmation")
            terminal.send(b"\x1b")
            assert git("for-each-ref") == source_refs, "cancelled Start changed refs"
            terminal.send("s")
            terminal.wait(lambda screen: "MANAGED WORKSPACE" in screen, "Start confirmation again")
            terminal.send("\r")
            terminal.wait(lambda screen: "Blocked" in screen and "MANAGED WORKSPACE" not in screen, "provisioned task")
            task = call("get_todo", id=task["id"])["todo"]
            managed = task["managed"]
            assert managed["state"]["stage"] == "ready", managed
            workspace = Path(managed["path"])
            assert managed["base_commit"] == base
            assert subprocess.check_output(["git", "-C", str(workspace), "rev-parse", "HEAD"]).decode().strip() == base
            assert (workspace / "tracked").read_text() == "base\n"
            assert not (workspace / "untracked").exists()
            (workspace / "user-edit").write_text("keep\n")
            refs = git("for-each-ref")
            duplicate = call("start", id=task["id"], expected_revision=task["revision"])
            assert duplicate["code"] == "invalid_state", duplicate
            assert git("for-each-ref") == refs
            assert len(git("worktree", "list", "--porcelain").split(b"worktree ")) == 3
            terminal.send("\r")
            terminal.wait(lambda screen: "Starting commit:" in screen and "Workspace ready" in screen, "managed details")
            terminal.quit()
            call("shutdown")
            deadline = time.monotonic() + 5
            while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            terminal = launch()
            terminal.send("l\r")
            terminal.wait(lambda screen: "Starting commit:" in screen, "details after restart")
            recovered = call("get_todo", id=task["id"])["todo"]
            assert recovered["managed"] == managed
            assert call("get_history", id=task["id"])["attempts"] == []
            assert (workspace / "user-edit").read_text() == "keep\n"
            assert git("status", "--porcelain=v1", "-z") == source_status
            assert (repo / ".git/index").read_bytes() == source_index
            assert (repo / "tracked").read_text() == "unstaged\n"
            assert (repo / "untracked").read_text() == "private\n"
            assert git("for-each-ref") == refs
            assert not marker.exists(), "provider was invoked"
            terminal.quit()
            print("Managed PTY passed: explicit Start, pinned commit, one worktree, dirty source preserved, ownership after restart, no agents")
        finally:
            for terminal in terminals:
                terminal.close()
            try:
                call("shutdown")
                deadline = time.monotonic() + 5
                while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
            except OSError:
                pass


if __name__ == "__main__":
    main()
