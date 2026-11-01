#!/usr/bin/env python3
"""Opt-in Unix PTY smoke test. Run after cargo build --bins."""

import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import tempfile
import termios
import time

BINARY = Path(__file__).resolve().parents[1] / "target/debug/menda"


def smoke(exit_key):
    master, slave = pty.openpty()
    before = termios.tcgetattr(slave)
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 110, 0, 0))
    with tempfile.TemporaryDirectory(prefix="menda-demo-smoke-") as directory:
        env = dict(os.environ, TERM="xterm-256color", HOME=directory)
        process = subprocess.Popen(
            [str(BINARY), "--demo"], stdin=slave, stdout=slave, stderr=slave,
            cwd=directory, env=env,
        )
        transcript = bytearray()

        def drain(seconds=0.2):
            deadline = time.monotonic() + seconds
            chunk = bytearray()
            while time.monotonic() < deadline:
                readable, _, _ = select.select([master], [], [], 0.02)
                if readable:
                    data = os.read(master, 65536)
                    chunk.extend(data)
                    transcript.extend(data)
            return chunk

        def send(keys):
            os.write(master, keys)
            return drain()

        try:
            drain(0.5)
            assert b"Demo" in transcript and b"Todo" in transcript
            send(b"n")
            assert b"required" in send(b"\x13"), "empty form must reject save"
            for value in (b"/demo/repo", b"Smoke title", b"Smoke objective", b"Works"):
                send(value)
                send(b"\t")
            saved_output = send(b"\x13")
            assert b"memory" in saved_output, repr(saved_output[-2000:])
            send(b"e\t edited\x13")
            send(b"\r")
            send(b"\x1b[6~")
            send(b"\x1b")
            send(b"lj\r")
            send(b"\x1b[6~")
            send(b"\x1b")
            assert b"review" in send(b"jjr").lower()
            for _ in range(5):
                send(b"\x1b[6~")
            # Resize while a screen is open, then return to the narrow board.
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 15, 40, 0, 0))
            process.send_signal(signal.SIGWINCH)
            drain()
            send(b"\x1b")
            send(exit_key)
            process.wait(timeout=5)
            drain()
            assert process.returncode == 0, transcript.decode(errors="replace")
            assert termios.tcgetattr(slave) == before, "terminal settings were not restored"
            assert b"\x1b[?1049l" in transcript, "alternate screen was not restored"
            assert list(Path(directory).iterdir()) == [], "demo created application files"
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
            os.close(master)
            os.close(slave)


if __name__ == "__main__":
    for key in (b"q", b"\x03"):
        smoke(key)
    print("PTY smoke passed: create/edit, details, review, resize, q/Ctrl-C, terminal restoration, no files")
