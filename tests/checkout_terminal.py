#!/usr/bin/env python3
"""Normal Current/New TUI workflow acceptance with explicitly selected native envelopes or opt-in Codex."""
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time
from production_terminal import Terminal


def main(mode="new", live=False, close_during=False, cancel=False):
    if live and os.environ.get("MENDA_CODEX_LIVE") != "1":
        raise SystemExit("SKIP: set MENDA_CODEX_LIVE=1 for actual Codex acceptance")
    root = Path(tempfile.mkdtemp(prefix="menda-codex-live-" if live else "menda-native-tui-", dir="/tmp"))
    (root / "home").mkdir()
    repo, data = root / "repo", root / "data"
    repo.mkdir()
    data.mkdir(mode=0o700)
    terminals = []

    def git(*args):
        return subprocess.check_output(["git", "-C", str(repo), *args])

    def commit(message):
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", message)

    git("init", "--quiet", "--initial-branch=main")
    (repo / "tracked").write_text("main\n")
    (repo / ".gitignore").write_text("__pycache__/\n.pytest_cache/\n")
    git("add", "tracked", ".gitignore")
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
    staged, unstaged = git("diff", "--cached", "--binary"), git("diff", "--binary")
    if live:
        command = shutil.which("codex")
        assert command, "installed Codex is required"
    else:
        command = root / "explicit-native-fixture.py"
        shutil.copy(Path(__file__).with_name("native_codex_fixture.py"), command)
        command.chmod(0o700)
        (data / "artifacts").mkdir(mode=0o700)
        (data / "artifacts/native-scenario").write_text("slow" if cancel else "delayed")
    (data / "menda.conf").write_text(
        'default_workspace_mode worktree\ndefault_base_branch main\nworktree_directory forbidden-worktrees\n'
        f'agent codex command "{command}"\nagent claude command /missing/unused-claude\n'
        'default_model gpt-6.1-sol\ndefault_effort low\nstep_timeout_seconds 180\nresume_sessions yes\nmax_review_iterations 2\nunattended_execution no\n')

    def call(kind, **fields):
        with socket.socket(socket.AF_UNIX) as stream:
            stream.settimeout(30)
            stream.connect(str(data / "run/menda.sock"))
            stream.sendall((json.dumps(dict(version=8, request_id=f"check-{time.monotonic_ns()}", kind=kind, **fields)) + "\n").encode())
            reply = json.loads(stream.makefile("rb").readline())
            return reply

    def launch():
        terminal = Terminal(root, repo, data, native_auth=live)
        terminals.append(terminal)
        terminal.wait(lambda screen: "Menda | Connected" in screen, "connected normal board")
        return terminal

    def wait_task(task_id, predicate, seconds=300):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            task = call("get_todo", id=task_id)["todo"]
            for terminal in terminals:
                if terminal.process.poll() is None:
                    terminal.drain(0.03)
            if predicate(task):
                return task
            if task["status"] == "blocked":
                raise AssertionError(f"Native workflow blocked: {json.dumps(task)}; evidence {root}")
            time.sleep(0.04)
        raise AssertionError(f"Task timed out: {task}; evidence {root}")

    try:
        terminal = launch()
        terminal.send("n")
        terminal.wait(lambda screen: "New Todo" in screen, "normal form")
        assert "Base branch" not in terminal.screen()
        objective = "Add a greeting function and a test. Use Python standard library only. Create greeting.py and test_greeting.py. Preserve the existing tracked and untracked original files."
        acceptance = "python3 -m unittest -v passes. greeting('Ada') returns 'Hello, Ada!'. Original staged, unstaged and untracked bytes are unchanged."
        terminal.send(str(repo) + "\tGreeting task\t" + objective + "\t" + acceptance + "\x13")
        terminal.wait(lambda screen: "Surveyor" in screen and "New Todo" not in screen, "saved Todo")
        saved = call("list_todos")["todos"][0]
        assert "workflow" not in saved and "execution" not in saved
        terminal.send("s")
        terminal.wait(lambda screen: "START OPTIONS" in screen and "Current branch: feature" in screen, "resolved Start choices")
        assert "> Current branch (default)" in terminal.screen()
        assert "Coming soon (disabled)" in terminal.screen()
        assert "read-only" in terminal.screen() and "workspace-write" in terminal.screen()
        terminal.send("\r")
        terminal.wait(lambda screen: "authorize" in screen, "missing consent refused")
        assert git("branch", "--show-current").decode().strip() == "feature"
        if mode == "new":
            terminal.send("\tui/new-topic")
        terminal.send("\x01")
        terminal.wait(lambda screen: "[x] Allow unattended agents" in screen, "explicit task consent")
        terminal.send("\r")
        terminal.wait(lambda screen: "START OPTIONS" not in screen and "Running" in screen, "started workflow")
        terminal.send("\r")
        terminal.wait(lambda screen: "Task details" in screen, "native details modal")
        task = wait_task(saved["id"], lambda t: t.get("execution", {}).get("contract", {}).get("contract", {}).get("step") == "implement" and t["execution"]["phase"]["phase"] == "running")
        assert task["workflow"]["simulated"] is False
        if cancel:
            terminal.send("c")
            terminal.wait(lambda screen: "Cancel this task?" in screen, "native cancellation confirmation")
            terminal.send("\r")
            task = wait_task(saved["id"], lambda t: t["status"] == "cancelled")
            assert task["execution"]["phase"]["stopped"] is True
        else:
            if close_during:
                terminal.quit()
            task = wait_task(saved["id"], lambda t: t["status"] == "needs_review")
            snapshot_id = task["production"]["pending_snapshot"]
            assert snapshot_id and task["status"] != "completed"
            if not close_during:
                terminal.quit()
                call("shutdown")
                deadline = time.monotonic() + 8
                while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
            terminal = launch()
            terminal.send(b"\x1b[H\r")  # Focus the saved task before opening details.
            terminal.wait(lambda screen: "Task details" in screen, "reconnected native details")
            terminal.send("h")
            terminal.wait(lambda screen: "Assess findings" in screen, "retained native history")
            history = call("get_executions", id=saved["id"])["executions"]
            assert {e["contract"]["contract"]["step"] for e in history} == {"plan", "implement", "review", "assess"}
            assert all(e["fixture"] is False and e["native_result"]["session_id"] for e in history)
            terminal.send("r")
            terminal.wait(lambda screen: "Snapshot:" in screen and snapshot_id in screen, "retained review identifier")
            for _ in range(12):
                terminal.send("\x1b[6~" * 7)
                terminal.drain(0.2)
                if "greeting.py" in terminal.screen() or "Task untracked changes" in terminal.screen():
                    break
                terminal.send("]")
                terminal.drain(0.2)
            terminal.wait(lambda screen: "greeting.py" in screen or "Task untracked changes" in screen, "retained real change view")
            terminal.send("a")
            terminal.wait(lambda screen: "APPROVE SNAPSHOT" in screen and snapshot_id in screen, "exact snapshot approval")
            terminal.send("\r")
            terminal.wait(lambda screen: "Done" in screen, "approved Done")
            task = call("get_todo", id=saved["id"])["todo"]
            assert task["status"] == "completed" and task["production"]["approved_snapshot"] == snapshot_id
            subprocess.run(["python3", "-B", "-m", "unittest", "-v"], cwd=repo, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        expected_branch = "ui/new-topic" if mode == "new" else "feature"
        assert git("branch", "--show-current").decode().strip() == expected_branch
        assert git("rev-parse", "HEAD").decode().strip() == head
        assert git("diff", "--cached", "--binary") == staged and git("diff", "--binary") == unstaged
        assert (repo / "untracked").read_bytes() == b"original untracked\0\xff\n"
        assert git("worktree", "list", "--porcelain").count(b"worktree ") == 1
        assert not (data / "forbidden-worktrees").exists()
        with sqlite3.connect(f"file:{data / 'menda.db'}?mode=ro", uri=True) as connection:
            assert connection.execute("SELECT count(*) FROM workspace_reservations").fetchone()[0] == 0
        terminal.quit()
        print(f"{'LIVE CODEX' if live else 'EXPLICIT NATIVE FIXTURE'} PTY passed ({mode}): consent, native steps/history, {'Cancel' if cancel else 'snapshot approval to Done'}, dirty source preserved, close/reconnect={close_during}; evidence {root}")
    finally:
        for terminal in terminals:
            terminal.close()
        try:
            call("shutdown")
            deadline = time.monotonic() + 8
            while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
        except OSError:
            pass
        if not live:
            shutil.rmtree(root)
        else:
            print(f"Live evidence retained at {root}")


if __name__ == "__main__":
    main()
