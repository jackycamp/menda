#!/usr/bin/env python3
"""Task 04 acceptance: real TUI, durable fake workflow, no provider invocations."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

sys.dont_write_bytecode = True
from production_terminal import Terminal


def main():
    with tempfile.TemporaryDirectory(prefix="menda-sim-ui-", dir="/tmp") as directory:
        root = Path(directory)
        (root / "home").mkdir()
        repo, data = root / "repo", root / "data"
        repo.mkdir()
        data.mkdir(mode=0o700)

        def git(*args):
            return subprocess.check_output(["git", "-C", str(repo), *args])

        git("init", "--quiet", "--initial-branch=main")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false", "commit", "--quiet", "--allow-empty", "-m", "Initial")
        dirty = repo / "notes.txt"
        dirty.write_text("Original user content\n")
        refs = git("for-each-ref", "--format=%(refname) %(objectname)")
        worktrees = git("worktree", "list", "--porcelain")
        marker = root / "provider-was-invoked"
        trap = root / "provider-trap"
        trap.write_text(f"#!/bin/sh\ntouch '{marker}'\nexit 1\n")
        trap.chmod(0o700)
        (data / "menda.conf").write_text(f'default_agent codex\ndefault_model default\ndefault_effort high\nagent codex command "{trap}"\nagent claude command "{trap}"\n')
        terminal = Terminal(root, repo, data, simulation=True)

        def call(kind, **fields):
            message = dict(version=7, kind=kind, request_id=f"check-{time.monotonic_ns()}", **fields)
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(5)
                stream.connect(str(data / "run/menda.sock"))
                stream.sendall((json.dumps(message) + "\n").encode())
                response = json.loads(stream.makefile("rb").readline())
                assert response["kind"] != "error", response
                return response

        def snapshot():
            return call("snapshot")["todos"]

        def await_task(task_id, status, after_revision=0):
            deadline = time.monotonic() + 18
            while time.monotonic() < deadline:
                terminal.drain()
                todo = call("get_todo", id=task_id)["todo"]
                if todo["status"] == status and todo["revision"] > after_revision:
                    terminal.drain(0.2)
                    return todo
            raise AssertionError(f"Expected {status}: {todo}\n{terminal.screen()}")

        def create(title):
            terminal.send("n")
            terminal.wait(lambda screen: "New Todo" in screen, "new task")
            # New task may prefill the repository after the first saved task.
            terminal.send(b"\x15")
            terminal.send(str(repo))
            for text in (f"\t{title}", "\tAdd a greeting function and a test", "\tGreeting test is described"):
                terminal.send(text)
            terminal.send(b"\x13")
            terminal.wait(lambda screen: title in screen and "New Todo" not in screen, "saved Todo")
            return next(todo for todo in snapshot() if todo["title"] == title)

        try:
            terminal.wait(lambda screen: "SIMULATION" in screen and "Todo" in screen, "labelled simulation board")
            first = create("Simulated greeting")
            terminal.send("s")
            terminal.wait(lambda screen: "Start SIMULATED workflow?" in screen, "explicit Start dialog")
            terminal.send("\r")
            ready = await_task(first["id"], "needs_review")
            terminal.wait(lambda screen: "Needs review" in screen, "review card")
            assert ready["workflow"]["effective"]["lead"]["agent"]["effort"] == "high"
            assert ready["workflow"]["effective"]["review"]["provider"] == "codex"
            terminal.send("r")
            terminal.wait(lambda screen: "SIMULATED review" in screen, "review screen")
            terminal.send("f")
            terminal.wait(lambda screen: "Feedback (required)" in screen, "change request dialog")
            terminal.send("Include an empty-name example")
            terminal.send(b"\x13")
            revised = await_task(first["id"], "needs_review", after_revision=ready["revision"])
            assert revised["workflow"]["revision_round"] == 1
            assert revised["workflow"]["feedback_history"] == ["Include an empty-name example"]
            assert revised["workflow"]["phase"]["review_token"] != ready["workflow"]["phase"]["review_token"]
            terminal.send("\r")
            terminal.wait(lambda screen: "Results:" in screen and "Assess findings" in screen and "↑" in screen, "recorded revision cycle in task graph")
            assert "PR: —" in terminal.screen() and "Branch: —" in terminal.screen()
            assert "Current pass" not in terminal.screen() and "Chronological execution" not in terminal.screen()
            terminal.send(b"\x1b[B")
            terminal.send("o")
            terminal.wait(lambda screen: "Results:" in screen, "disabled Open preserves task graph")
            terminal.send(b"\x1b")
            terminal.send("a")
            terminal.wait(lambda screen: "Approve this SIMULATED review?" in screen, "approval dialog")
            terminal.send("\r")
            await_task(first["id"], "completed")
            terminal.wait(lambda screen: "Done (1)" in screen, "Done after explicit approval")
            terminal.send("h")
            terminal.send("h")  # Return from Done to Todo column.
            second = create("Clarify greeting")
            terminal.send("s")
            terminal.wait(lambda screen: "Start SIMULATED workflow?" in screen, "second Start dialog")
            terminal.send("\t")
            terminal.wait(lambda screen: "Needs clarification" in screen, "clarification scenario")
            terminal.send("\r")
            blocked = await_task(second["id"], "blocked")
            question = blocked["workflow"]["phase"]["requested_information"]
            assert question
            terminal.send("\r")
            terminal.wait(lambda screen: "Results:" in screen and blocked["workflow"]["phase"]["reason"] in screen, "saved block reason in graph")
            terminal.send("f")
            terminal.wait(lambda screen: "Response (required)" in screen and question in screen, "saved clarification question before response")
            terminal.send("Use Hello")
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "Response (required)" not in screen, "recorded response")
            assert call("get_todo", id=second["id"])["todo"]["status"] == "blocked"
            terminal.send("s")
            clarified = await_task(second["id"], "needs_review")
            assert clarified["workflow"]["clarification_history"] == ["Use Hello"]
            attempts = call("get_history", id=first["id"])["attempts"]
            assert len(attempts) == 8
            assert all(attempt["session_id"].startswith("sim-") for attempt in attempts)
            terminal.quit()
            assert not marker.exists(), "provider command was invoked"
            assert dirty.read_text() == "Original user content\n"
            assert git("for-each-ref", "--format=%(refname) %(objectname)") == refs
            assert git("worktree", "list", "--porcelain") == worktrees
            assert list((data / "worktrees").iterdir()) == []
            assert any((data / "artifacts").rglob("result.json"))
            print("Simulation PTY passed: create, Start, progress, review, feedback, revision, explicit approval to Done, clarification and manual Resume; no provider, source, branch, or worktree changes")
        finally:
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
