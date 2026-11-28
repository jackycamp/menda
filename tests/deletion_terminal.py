#!/usr/bin/env python3
"""Delete stopped tasks through real PTYs; active work needs Cancel, all resources remain."""
import json
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time
from production_terminal import Terminal


def main():
    with tempfile.TemporaryDirectory(prefix="menda-delete-", dir="/tmp") as directory:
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
            "commit", "--quiet", "--allow-empty", "-m", "base")
        (repo / "original.txt").write_bytes(b"original dirty bytes\0\xff")
        (data / "menda.conf").write_text(
            f'worktree_directory "{data / "worktrees"}"\nstep_timeout_seconds 20\n'
            'agent codex command /missing/provider\nagent claude command /missing/provider\n')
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
            terminal.wait(lambda screen: "Menda | FIXTURE EXECUTION" in screen and "Connected." in screen, "connected fixture board")
            return terminal
        def task_status(status):
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                tasks = call("list_todos")["todos"]
                if tasks and tasks[0]["status"] == status:
                    return tasks[0]
                terminal.drain(.03)
            raise AssertionError(f"task did not reach {status}: {tasks}")
        def save(title):
            terminal.send("n")
            terminal.wait(lambda screen: "New Todo" in screen, "task form")
            terminal.send("\x15" + str(repo) + "\t" + title + "\tRetain workspace files\tKeep evidence\x13")
            terminal.wait(lambda screen: "New Todo" not in screen and "SELECTED TASK" in screen and title[:15] in screen, "saved task")
            assert [task["title"] for task in call("list_todos")["todos"]] == [title], "saved full title"
        try:
            terminal = launch()
            save("Active deletion")
            terminal.send("s")
            terminal.wait(lambda screen: "Start FIXTURE subprocess?" in screen, "fixture Start")
            terminal.send("\t\t\r")
            active = task_status("running")
            terminal.wait(lambda screen: "Running" in screen, "running event applied")
            terminal.send("d")
            terminal.wait(lambda screen: "Delete task?" in screen, "active task confirmation on board")
            terminal.send("\r")
            terminal.wait(lambda screen: "Cancel this task first" in screen, "daemon rejection remains visible")
            assert call("get_todo", id=active["id"])["kind"] == "todo"
            terminal.send("\x1b")
            terminal.drain()
            terminal.send("\r")
            terminal.wait(lambda screen: "FIXTURE EXECUTION" in screen and "Results:" in screen, "active details")
            terminal.send("c")
            terminal.wait(lambda screen: "Cancel FIXTURE invocation?" in screen, "Cancel first")
            terminal.send("\r")
            cancelled = task_status("cancelled")
            assert cancelled["execution"]["phase"]["stopped"]
            workspace = Path(cancelled["managed"]["path"])
            artifacts = Path(cancelled["execution"]["spec"]["artifacts"])
            terminal.send("\r")
            terminal.wait(lambda screen: "FIXTURE EXECUTION" in screen and "Results:" in screen, "cancelled details")
            terminal.send("d")
            terminal.wait(lambda screen: "Delete task?" in screen, "delete from started details")
            terminal.send("\r")
            terminal.wait(lambda screen: "Delete task?" not in screen and "Surveyor" in screen and "Active deletion" not in screen and "SELECTED TASK" not in screen, "cancelled task removed")
            terminal.send("\r")
            terminal.drain(.1)
            assert "Results:" not in terminal.screen(), "deleted task reopened"
            assert call("list_todos")["todos"] == []
            assert workspace.exists() and artifacts.joinpath("stdout.log").exists()
            save("Stopped blocked deletion")
            terminal.send("s")
            terminal.wait(lambda screen: "Start FIXTURE subprocess?" in screen, "second Start")
            terminal.send("\r")
            blocked = task_status("blocked")
            assert blocked["execution"]["phase"]["stopped"]
            blocked_workspace = Path(blocked["managed"]["path"])
            terminal.wait(lambda screen: "Blocked" in screen, "stopped event applied")
            terminal.send("d")
            terminal.wait(lambda screen: "Delete task?" in screen, "blocked deletion on board")
            terminal.send("\r")
            terminal.wait(lambda screen: "Delete task?" not in screen and "Surveyor" in screen and "Stopped blocked" not in screen and "SELECTED TASK" not in screen, "blocked deleted directly")
            terminal.send("\r")
            terminal.drain(.1)
            assert "Results:" not in terminal.screen(), "deleted task reopened"
            assert call("list_todos")["todos"] == []
            assert blocked_workspace.joinpath("fixture-output.txt").exists()
            assert (repo / "original.txt").read_bytes() == b"original dirty bytes\0\xff"
            with sqlite3.connect(f"file:{data / 'menda.db'}?mode=ro", uri=True) as connection:
                assert connection.execute("SELECT count(*) FROM workspace_reservations").fetchone()[0] == 0
                assert connection.execute("SELECT count(*) FROM executions").fetchone()[0] == 2
                assert connection.execute("SELECT count(*) FROM todos WHERE deleted_at IS NOT NULL").fetchone()[0] == 2
                assert connection.execute("SELECT count(*) FROM projects").fetchone()[0] == 1
            terminal.quit()
            call("shutdown")
            deadline = time.monotonic() + 8
            while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                time.sleep(.02)
            terminal = launch()
            terminal.send("\r")
            terminal.drain(.1)
            assert "Results:" not in terminal.screen(), "deleted task reopened"
            assert call("list_todos")["todos"] == []
            assert workspace.exists() and blocked_workspace.exists() and artifacts.exists()
            terminal.quit()
            print("Deletion PTY passed: active rejection, Cancel then delete from details, stopped Blocked delete from board, retained resources/history, restart")
        finally:
            for terminal in terminals:
                terminal.close()
            try:
                call("shutdown")
                deadline = time.monotonic() + 8
                while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                    time.sleep(.02)
            except OSError:
                pass

if __name__ == "__main__":
    main()
