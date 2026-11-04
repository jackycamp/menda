#!/usr/bin/env python3
"""Current/New branch Start acceptance in a disposable dirty checkout and private app."""
import json
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
from production_terminal import Terminal


def main(mode="new"):
    with tempfile.TemporaryDirectory(prefix="menda-checkout-", dir="/tmp") as directory:
        root = Path(directory)
        (root / "home").mkdir()
        repo, data = root / "repo", root / "data"
        repo.mkdir()
        data.mkdir(mode=0o700)

        def git(*args):
            return subprocess.check_output(["git", "-C", str(repo), *args])

        def commit(message):
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
                "commit", "--quiet", "-m", message)

        git("init", "--quiet", "--initial-branch=main")
        (repo / "tracked").write_text("main\n")
        git("add", "tracked")
        commit("Main")
        git("checkout", "--quiet", "-b", "feature")
        (repo / "tracked").write_text("feature\n")
        git("add", "tracked")
        commit("Feature")
        head = git("rev-parse", "HEAD").decode().strip()
        assert head != git("rev-parse", "main").decode().strip()
        (repo / "tracked").write_bytes(b"staged\0binary\n")
        git("add", "tracked")
        (repo / "tracked").write_bytes(b"unstaged\0binary\n")
        (repo / "untracked").write_bytes(b"original untracked\0\xff\n")
        status = git("status", "--porcelain=v1", "-z")
        staged, unstaged = git("diff", "--cached", "--binary"), git("diff", "--binary")
        refs = git("for-each-ref")
        worktrees = git("worktree", "list", "--porcelain")
        trap = root / "provider-trap"
        marker = root / "provider-invoked"
        trap.write_text(f"#!/bin/sh\ntouch '{marker}'\nexit 1\n")
        trap.chmod(0o700)
        (data / "menda.conf").write_text(
            'default_workspace_mode worktree\ndefault_base_branch main\nworktree_directory forbidden-worktrees\n'
            f'agent codex command "{trap}"\nagent claude command "{trap}"\n')
        terminals = []

        def call(kind, **fields):
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(15)
                stream.connect(str(data / "run/menda.sock"))
                stream.sendall((json.dumps(dict(version=6, request_id=f"check-{time.monotonic_ns()}", kind=kind, **fields)) + "\n").encode())
                return json.loads(stream.makefile("rb").readline())

        def launch():
            terminal = Terminal(root, repo, data)
            terminals.append(terminal)
            terminal.wait(lambda screen: "Menda | Connected" in screen, "connected normal board")
            return terminal

        try:
            terminal = launch()
            terminal.send("n")
            terminal.wait(lambda screen: "New Todo" in screen, "normal form")
            assert "Base branch" not in terminal.screen(), "normal form exposes an obsolete base field"
            terminal.send(str(repo) + "\tCheckout greeting\tPreserve existing work\tRetain initial changes")
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "Checkout greeting" in screen and "New Todo" not in screen, "saved Todo")
            task = call("list_todos")["todos"][0]
            assert task["status"] == "todo" and "checkout" not in task
            assert git("for-each-ref") == refs
            terminal.send("\r")
            terminal.wait(lambda screen: "Current branch" in screen and "Worktree: Coming" in screen and "soon." in screen, "normal Todo details")
            assert "Base choice:" not in terminal.screen() and "(not created)" not in terminal.screen()
            terminal.send(b"\x1b")
            terminal.send("s")
            terminal.wait(lambda screen: "START OPTIONS" in screen and "HEAD:" in screen, "current checkout preview")
            assert "> Current branch (default)" in terminal.screen()
            assert "Worktree" in terminal.screen() and "Coming soon (disabled)" in terminal.screen()
            assert "Current branch: feature" in terminal.screen()
            rejected = call("start", id=task["id"], expected_revision=task["revision"], choice={"mode": "worktree"})
            assert rejected["code"] == "worktree_unavailable", rejected
            assert git("for-each-ref") == refs and git("worktree", "list", "--porcelain") == worktrees
            terminal.send(b"\x1b")
            assert call("get_todo", id=task["id"])["todo"]["status"] == "todo"
            terminal.send("s")
            terminal.wait(lambda screen: "HEAD:" in screen and "START OPTIONS" in screen, "Start preview again")
            if mode == "new":
                terminal.send("\t")
                terminal.send("ui/new-topic")
                terminal.wait(lambda screen: "New branch name: ui/new-topic" in screen, "new branch name")
            terminal.send("\r")
            terminal.wait(lambda screen: "Blocked" in screen and "START OPTIONS" not in screen, "prepared checkout")
            task = call("get_todo", id=task["id"])["todo"]
            checkout = task["checkout"]
            assert checkout["state"]["phase"] == "ready", checkout
            assert checkout["preparation_completed_at"] is not None
            assert Path(checkout["workspace"]["path"]) == repo.resolve()
            assert checkout["starting_commit"] == head
            expected_branch = "ui/new-topic" if mode == "new" else "feature"
            assert checkout["branch"] == expected_branch
            assert git("branch", "--show-current").decode().strip() == expected_branch
            assert git("rev-parse", "HEAD").decode().strip() == head
            assert "managed" not in task and "execution" not in task and "workflow" not in task
            assert git("status", "--porcelain=v1", "-z") == status
            assert git("diff", "--cached", "--binary") == staged and git("diff", "--binary") == unstaged
            assert (repo / "untracked").read_bytes() == b"original untracked\0\xff\n"
            assert git("worktree", "list", "--porcelain").count(b"worktree ") == 1
            assert not (data / "forbidden-worktrees").exists()
            if mode == "current":
                assert git("for-each-ref") == refs
            after_refs = git("for-each-ref")
            duplicate = call("start", id=task["id"], expected_revision=task["revision"])
            assert duplicate["code"] == "invalid_state"
            assert git("for-each-ref") == after_refs
            evidence = Path(checkout["baseline"]["directory"])
            assert (evidence / "status.z").read_bytes() == status
            assert (evidence / "staged.patch").read_bytes() == staged
            assert json.loads((evidence / "untracked-hashes.json").read_text())[0]["path"] == "untracked"
            terminal.send("\r")
            terminal.wait(lambda screen: "Starting HEAD:" in screen and "Pre-existing changes" in screen, "checkout details")
            terminal.quit()
            call("shutdown")
            deadline = time.monotonic() + 5
            while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            terminal = launch()
            terminal.send("l\r")
            terminal.wait(lambda screen: "Starting HEAD:" in screen, "checkout details after restart")
            recovered = call("get_todo", id=task["id"])["todo"]
            assert recovered["checkout"] == checkout
            assert call("get_history", id=task["id"])["attempts"] == []
            (repo / "later-user-edit").write_text("keep this edit too\n")
            terminal.send("c")
            terminal.wait(lambda screen: "Cancel this prepared checkout task?" in screen, "release confirmation")
            terminal.send("\r")
            terminal.wait(lambda screen: "Cancelled" in screen, "cancelled preparation")
            assert call("get_todo", id=task["id"])["todo"]["status"] == "cancelled"
            with sqlite3.connect(data / "menda.db") as connection:
                assert connection.execute("SELECT count(*) FROM workspace_reservations").fetchone()[0] == 0
            assert (repo / "later-user-edit").read_text() == "keep this edit too\n"
            assert git("for-each-ref") == after_refs
            assert git("diff", "--cached", "--binary") == staged and git("diff", "--binary") == unstaged
            assert evidence.exists() and not marker.exists()
            terminal.quit()
            print(f"Checkout PTY passed ({mode}): explicit choices, disabled worktree, pinned feature HEAD, same dirty checkout, initial evidence, restart, safe Cancel; no providers")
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
