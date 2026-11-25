#!/usr/bin/env python3
"""Supervised fixture acceptance: disposable repo, isolated app, no provider executable."""
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from production_terminal import Terminal


def main():
    with tempfile.TemporaryDirectory(prefix="menda-runner-", dir="/tmp") as directory:
        root = Path(directory)
        (root / "home").mkdir()
        repo, data = root / "repo", root / "data"
        repo.mkdir()
        data.mkdir(mode=0o700)

        def git(*args):
            return subprocess.check_output(["git", "-C", str(repo), *args])

        git("init", "--quiet", "--initial-branch=main")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
            "commit", "--quiet", "--allow-empty", "-m", "Fixture base")
        (repo / "notes.txt").write_text("source-only changes\n")
        trap = root / "provider-trap"
        marker = root / "provider-invoked"
        trap.write_text(f"#!/bin/sh\ntouch '{marker}'\nexit 1\n")
        trap.chmod(0o700)
        (data / "menda.conf").write_text(
            f'worktree_directory "{data / "worktrees"}"\nstep_timeout_seconds 30\n'
            f'agent codex command "{trap}"\nagent claude command "{trap}"\n')
        terminals = []

        def call(kind, **fields):
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(15)
                stream.connect(str(data / "run/menda.sock"))
                stream.sendall((json.dumps(dict(version=8, request_id=f"check-{time.monotonic_ns()}", kind=kind, **fields)) + "\n").encode())
                return json.loads(stream.makefile("rb").readline())

        def launch():
            terminal = Terminal(root, repo, data, fixture_execution=True)
            terminals.append(terminal)
            terminal.wait(lambda screen: "Menda | FIXTURE EXECUTION" in screen, "fixture board")
            return terminal

        def wait(predicate, description):
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                value = call("list_todos")["todos"][0]
                if predicate(value):
                    return value
                time.sleep(0.02)
            raise AssertionError(description)

        try:
            terminal = launch()
            terminal.send("n")
            terminal.wait(lambda screen: "New Todo" in screen, "fixture task form")
            terminal.send(str(repo) + "\tSupervised fixture\tWrite fixture evidence\tRetain files and logs")
            terminal.send(b"\x13")
            terminal.wait(lambda screen: "Supervised fixture" in screen and "New Todo" not in screen, "saved Todo")
            assert call("list_todos")["todos"][0]["status"] == "todo"
            terminal.send("s")
            terminal.wait(lambda screen: "Start FIXTURE subprocess?" in screen, "explicit fixture Start")
            terminal.send("\t\t")
            terminal.wait(lambda screen: "Scenario: child" in screen, "child scenario")
            terminal.send("\r")
            active = wait(lambda task: task.get("execution", {}).get("phase", {}).get("phase") == "running", "running fixture")
            workspace = Path(active["managed"]["path"])
            artifacts = Path(active["execution"]["spec"]["artifacts"])
            deadline = time.monotonic() + 5
            while not (workspace / "fixture-descendant.pid").exists():
                assert time.monotonic() < deadline, "fixture child not started"
                terminal.drain()
            child = int((workspace / "fixture-descendant.pid").read_text())
            execution_id = active["execution"]["id"]
            for stream in ("stdout", "stderr"):
                log = call("read_log", execution_id=execution_id, stream=stream, offset=0, limit=256)
                assert log["kind"] == "log" and "FIXTURE" in log["text"], log
            started = time.monotonic()
            assert call("ping")["kind"] == "pong"
            assert time.monotonic() - started < 1, "Ping blocked on execution"
            terminal.quit()
            assert call("get_todo", id=active["id"])["todo"]["execution"]["id"] == execution_id
            terminal = launch()
            terminal.send(b"\x1b[H\r")  # Focus the saved task before opening details.
            terminal.wait(lambda screen: "FIXTURE EXECUTION" in screen and "Results:" in screen and "Running" in screen, "reconnected task graph")
            terminal.send("o")
            terminal.send("j")
            terminal.send("c")
            terminal.wait(lambda screen: "Cancel FIXTURE invocation?" in screen, "explicit Cancel")
            terminal.send("\r")
            done = wait(lambda task: task["status"] == "cancelled", "cancelled fixture")
            assert done["execution"]["phase"]["stopped"] is True
            assert done["execution"]["phase"]["success"] is False
            assert (workspace / "fixture-output.txt").exists()
            assert (artifacts / "stdout.log").exists() and (artifacts / "stderr.log").exists()
            status = subprocess.run(["/bin/ps", "-p", str(child), "-o", "stat="], capture_output=True, text=True).stdout.strip()
            assert not status or status.startswith("Z"), "fixture child survived cancellation"
            assert (repo / "notes.txt").read_text() == "source-only changes\n"
            assert not marker.exists(), "a provider was invoked"
            terminal.quit()
            print("Fixture PTY passed: real writes and both streams, responsive UI, close/reconnect retains execution, Cancel stops child group, files/logs preserved, no providers")
        finally:
            for terminal in terminals:
                terminal.close()
            try:
                call("shutdown")
                deadline = time.monotonic() + 6
                while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
            except OSError:
                pass


if __name__ == "__main__":
    main()
