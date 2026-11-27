#!/usr/bin/env python3
"""Task 03 acceptance through real PTYs, an isolated daemon, and a disposable Git repo."""

import codecs
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import socket
import struct
import subprocess
import tempfile
import termios
import time
import unicodedata

BINARY = Path(__file__).resolve().parents[1] / "target/debug/menda"


class Terminal:
    def __init__(self, root, repo, data, demo=False, simulation=False, fixture_execution=False, native_auth=False, term_name="xterm-256color", demo_large=False, capture_ansi=False, initial_size=(110, 38), kitty_graphics=False):
        self.master, self.slave = pty.openpty()
        self.before = termios.tcgetattr(self.slave)
        self.kitty_graphics = kitty_graphics
        self.width, self.height = initial_size
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", self.height, self.width, 0, 0))
        self.grid = [[" "] * self.width for _ in range(self.height)]
        self.x = self.y = 0
        self.alternate = False
        self.pending = ""
        self.ansi = bytearray() if capture_ansi else None
        self.decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        if demo_large:
            arguments = [str(BINARY), "--demo-large"]
        elif demo:
            arguments = [str(BINARY), "--demo"]
        elif simulation:
            arguments = [str(BINARY), "--simulate", "--data-dir", str(data)]
        elif fixture_execution:
            arguments = [str(BINARY), "--fixture-execution", "--data-dir", str(data)]
        else:
            arguments = [str(BINARY), "--data-dir", str(data)]
        env = dict(os.environ, TERM=term_name, HOME=os.environ.get("HOME", str(root / "home")) if native_auth else str(root / "home"))
        if kitty_graphics:
            env["KITTY_WINDOW_ID"] = "1"
            env.pop("TMUX", None)
            env.pop("STY", None)
        else:
            env.pop("KITTY_WINDOW_ID", None)
        self.process = subprocess.Popen(arguments, stdin=self.slave,
            stdout=self.slave, stderr=self.slave, cwd=repo,
            env=env,
        )

    def screen(self):
        return "\n".join("".join(row) for row in self.grid)

    def drain(self, seconds=0.1):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.02)[0]:
                chunk = os.read(self.master, 65536)
                if self.ansi is not None:
                    self.ansi.extend(chunk)
                self.pending += self.decoder.decode(chunk)
                self.parse()

    def parse(self):
        i = 0
        while i < len(self.pending):
            c = self.pending[i]
            if c == "\x1b":
                if self.pending[i + 1:i + 2] in ("_", "]"):
                    end = self.pending.find("\x1b\\", i + 2)
                    bell = self.pending.find("\x07", i + 2) if self.pending[i + 1] == "]" else -1
                    if bell >= 0 and (end < 0 or bell < end):
                        i = bell + 1
                        continue
                    if end < 0:
                        break
                    i = end + 2
                    continue
                match = re.match(r"\x1b\[([0-?]*)([ -/]*)([@-~])", self.pending[i:])
                if not match:
                    if i + 1 == len(self.pending) or self.pending[i + 1] == "[":
                        break
                    i += 2
                    continue
                parameters, _, command = match.groups()
                numbers = [int(n or 0) for n in parameters.split(";")] if re.fullmatch(r"[0-9;]*", parameters) else []
                if parameters == "?1049" and command in ("h", "l"):
                    self.alternate = command == "h"
                if command in ("H", "f"):
                    self.y = max(0, (numbers[0] if numbers else 1) - 1)
                    self.x = max(0, (numbers[1] if len(numbers) > 1 else 1) - 1)
                elif command == "J" and numbers == [2]:
                    self.grid = [[" "] * self.width for _ in range(self.height)]
                elif command in ("K", "X"):
                    number = numbers[0] if numbers else 0
                    start = 0 if command == "K" and number in (1, 2) else self.x
                    if command == "X":
                        stop = min(self.width, self.x + (number or 1))
                    else:
                        stop = self.x + 1 if number == 1 else self.width
                    for x in range(start, stop):
                        if self.y < self.height:
                            self.grid[self.y][x] = " "
                i += len(match.group())
                continue
            if c == "\r":
                self.x = 0
            elif c == "\n":
                self.y += 1
            elif c >= " " and not unicodedata.combining(c):
                if self.x < self.width and self.y < self.height:
                    self.grid[self.y][self.x] = c
                self.x += 2 if unicodedata.east_asian_width(c) in ("W", "F") else 1
            i += 1
        self.pending = self.pending[i:]

    def send(self, keys):
        os.write(self.master, keys.encode() if isinstance(keys, str) else keys)
        self.drain()

    def wait(self, predicate, description, seconds=18):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.drain()
            if predicate(self.screen()):
                return
            if self.process.poll() is not None:
                break
        raise AssertionError(f"Timed out: {description}\n{self.screen()}")

    def resize(self, width, height):
        self.drain()
        if (width,height)==(self.width,self.height):
            return
        self.width, self.height = width, height
        self.grid = [[" "] * width for _ in range(height)]
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", height, width, 0, 0))
        import signal
        self.process.send_signal(signal.SIGWINCH)

    def quit(self, key=b"\x03"):
        self.send(key)
        self.process.wait(timeout=5)
        self.drain()
        assert self.process.returncode == 0, self.screen()
        assert not self.alternate, "alternate screen not restored"
        after = termios.tcgetattr(self.slave)
        before = self.before.copy()
        if self.kitty_graphics:
            # Darwin can set PENDIN when raw input is restored to canonical mode.
            # It's a pending line discipline flag, not part of the app's mode.
            pending = getattr(termios, "PENDIN", 0)
            before[3] &= ~pending
            after[3] &= ~pending
        assert after == before, ("terminal not restored", before, after)

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()
        os.close(self.master)
        os.close(self.slave)


def main():
    with tempfile.TemporaryDirectory(prefix="menda-tui-", dir="/tmp") as directory:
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
        dirty.write_text("Existing user content\n")
        refs = git("for-each-ref", "--format=%(refname) %(objectname)")
        worktrees = git("worktree", "list", "--porcelain")
        (data / "menda.conf").write_text("default_base_branch current\nagent codex command /missing/codex\nagent claude command /missing/claude\nunattended_execution yes\n")
        terminals = []

        def call(kind, **fields):
            request = dict(version=8, request_id=f"check-{time.monotonic_ns()}", kind=kind, **fields)
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(5)
                stream.connect(str(data / "run/menda.sock"))
                stream.sendall((json.dumps(request) + "\n").encode())
                response = json.loads(stream.makefile("rb").readline())
                assert response["kind"] != "error", response
                return response

        def start():
            terminal = Terminal(root, repo, data)
            terminals.append(terminal)
            terminal.wait(lambda screen: "Menda | Connected" in screen, "connected persistent board")
            return terminal

        def saved(terminal, title):
            terminal.wait(lambda screen: title in screen and "New Todo" not in screen and "Edit Todo" not in screen, "saved Todo on board")

        try:
            first = start()
            first.send("p")
            first.wait(lambda screen: "Register repository" in screen, "repository modal")
            first.send(str(repo))
            first.send(b"\x13")
            first.wait(lambda screen: "Register repository" not in screen, "repository registered")
            assert len(call("list_projects")["projects"]) == 1
            first.send("n")
            first.wait(lambda screen: "New Todo" in screen, "task modal")
            assert "Base branch" not in first.screen(), "normal Todo form must not expose the obsolete base field"
            for text in ("\tPersisted greeting", "\tAdd a greeting function and a test", "\tThe test passes"):
                first.send(text)
            first.send(b"\x13")
            saved(first, "Persisted greeting")
            todo = call("list_todos")["todos"][0]
            assert todo["planned"]["base_branch"] == "main"
            assert todo["planned"]["implementation"]["agent"]["command"] == "/missing/codex"
            assert todo["planned"]["unattended_opt_in"] is False
            assert todo["status"] == "todo"
            first.quit()
            second = start()
            saved(second, "Persisted greeting")
            observer = start()
            second.send("e")
            second.wait(lambda screen: "Edit Todo" in screen, "edit modal")
            second.send(b"\t\x15")
            second.send("Edited greeting")
            second.send(b"\x13")
            saved(second, "Edited greeting")
            saved(observer, "Edited greeting")
            assert call("get_todo", id=todo["id"])["todo"]["revision"] == 2
            old_pid = call("ping")["pid"]
            call("shutdown")
            # Both open TUIs reconnect and use the persisted event cursor.
            deadline = time.monotonic() + 18
            while time.monotonic() < deadline:
                second.drain()
                observer.drain()
                try:
                    if call("ping")["pid"] != old_pid:
                        break
                except (OSError, AssertionError):
                    pass
                time.sleep(0.05)
            else:
                raise AssertionError("TUI did not restart/reconnect to daemon")
            saved(second, "Edited greeting")
            second.send("e")
            second.wait(lambda screen: "Edit Todo" in screen, "edit after reconnect")
            second.send(b"\t\x15")
            second.send("Reconnected greeting")
            second.send(b"\x13")
            saved(second, "Reconnected greeting")
            saved(observer, "Reconnected greeting")
            assert call("get_todo", id=todo["id"])["todo"]["revision"] == 3
            second.send("d")
            second.wait(lambda screen: "Delete task?" in screen, "delete confirmation")
            second.send(b"\x1b")
            assert len(call("list_todos")["todos"]) == 1, "cancel must keep task"
            observer.send("\r")
            observer.wait(lambda screen: "Task details" in screen, "observer details before deletion")
            second.send("d")
            second.wait(lambda screen: "Delete task?" in screen, "delete confirmation again")
            second.send("y")
            second.wait(lambda screen: "Surveyor" in screen and "Reconnected greeting" not in screen and "Delete task?" not in screen, "deleted Todo removed from board")
            observer.wait(lambda screen: "Surveyor" in screen and "Reconnected greeting" not in screen and "Task details" not in screen, "remote deletion closes details")
            assert call("list_todos")["todos"] == []
            assert len(call("list_projects")["projects"]) == 1
            second.quit()
            observer.quit()
            call("shutdown")
            deadline = time.monotonic() + 5
            while (data / "run/menda.sock").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            reopened = start()
            reopened.wait(lambda screen: "Surveyor" in screen and "Reconnected greeting" not in screen, "deletion survives reopen and restart")
            reopened.quit()
            assert git("for-each-ref", "--format=%(refname) %(objectname)") == refs
            assert git("worktree", "list", "--porcelain") == worktrees
            assert dirty.read_text() == "Existing user content\n"
            assert list((data / "worktrees").iterdir()) == []
            assert list((data / "artifacts").iterdir()) == []
            print("Production PTY passed: register, save, reopen, edit, live updates, daemon reconnect, confirmed deletion, terminal restoration; no agents, branches, or worktrees created")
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
