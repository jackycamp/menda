#!/usr/bin/env python3
"""Create and revisit durable project territories through the graphical Kitty frontend.

The PTY parser observes terminal text and skips graphics payloads; it does not
verify native Kitty appearance.
"""

import json
from pathlib import Path
import socket
import subprocess
import tempfile
import time

from production_terminal import Terminal


def initialize_repo(repo):
    repo.mkdir()
    subprocess.run(
        ["git", "-C", str(repo), "init", "--quiet", "--initial-branch=main"], check=True
    )
    subprocess.run(
        ["git", "-C", str(repo), "-c", "user.name=Fixture", "-c",
         "user.email=fixture@example.invalid", "-c", "core.hooksPath=/dev/null",
         "-c", "commit.gpgsign=false", "commit", "--quiet", "--allow-empty", "-m", "Initial"],
        check=True,
    )


def main():
    with tempfile.TemporaryDirectory(prefix="menda-kitty-", dir="/tmp") as directory:
        root = Path(directory)
        data = root / "data"
        (root / "home").mkdir()
        data.mkdir(mode=0o700)
        (data / "menda.conf").write_text("agent codex command /missing/codex\n")
        first, second = root / "first", root / "second"
        for repo in (first, second):
            initialize_repo(repo)

        def ipc(kind, **fields):
            request = dict(version=8, request_id=f"kitty-{time.monotonic_ns()}", kind=kind, **fields)
            with socket.socket(socket.AF_UNIX) as stream:
                stream.settimeout(5)
                stream.connect(str(data / "run/menda.sock"))
                stream.sendall((json.dumps(request) + "\n").encode())
                response = json.loads(stream.makefile("rb").readline())
                assert response["kind"] != "error", response
                return response

        def shutdown():
            endpoint = data / "run/menda.sock"
            if endpoint.exists():
                ipc("shutdown")
                deadline = time.monotonic() + 5
                while endpoint.exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                assert not endpoint.exists(), "isolated daemon did not shut down"

        def open_map():
            terminal = Terminal(
                root, first, data, term_name="xterm-kitty",
                kitty_graphics=True, capture_ansi=True, initial_size=(100, 32),
            )
            try:
                terminal.wait(lambda screen: "Minimap" in screen, "live map with minimap")
                assert b"_Ga=p,i=370291," in terminal.ansi
                return terminal
            except BaseException:
                terminal.close()
                raise

        def visible(*words):
            return lambda screen: all(word in screen for word in words)

        def new_project(terminal, repo, name):
            terminal.send("p")
            terminal.wait(visible("New project", "Repository"), "project form")
            terminal.send(b"\x15" + str(repo).encode() + b"\t" + name.encode() + b"\x13")
            terminal.wait(visible("Project saved."), f"{name} saved")

        def new_task(terminal, project, title, summary):
            terminal.send("n")
            terminal.wait(visible(f"New task in {project}", "Title"), "project-bound task form")
            terminal.send(f"{title}\t{summary}\x13")
            terminal.wait(visible(title, summary, "Not started"), "selected task card")

        def coords(snapshot):
            return {(p["target"]["kind"], p["target"]["id"]): tuple(p["hex"])
                    for p in snapshot["placements"]}

        terminal = None
        try:
            terminal = open_map()
            terminal.wait(visible("Press p"), "connection to the empty map")
            terminal.send("n")
            terminal.wait(visible("Point the crosshair at a territory"), "task requires a project")
            new_project(terminal, first, "Orchard")
            initial = ipc("snapshot")
            assert len(initial["projects"]) == 1 and initial["todos"] == []
            assert "ORCH" in terminal.screen(), terminal.screen()
            new_task(terminal, "Orchard", "Audit build configuration", "Inspect options for nightly builds.")
            terminal.send("p")
            terminal.wait(visible("That hex is occupied"), "cannot place a project on a task")
            terminal.send("hhhhhh")
            new_project(terminal, second, "Harbor")
            new_task(terminal, "Harbor", "Check release notes", "Read the release notes.")
            # Pan directly back to Orchard without changing the Harbor focus.
            terminal.send("llllll")
            new_task(terminal, "Orchard", "Verify config defaults", "Check the default target.")
            snapshot = ipc("snapshot")
            owner = {p["name"]: p["id"] for p in snapshot["projects"]}
            todos = {t["title"]: t for t in snapshot["todos"]}
            cells = coords(snapshot)
            origin = cells["project", owner["Orchard"]]
            first_task, second_task = (
                todos["Audit build configuration"], todos["Verify config defaults"]
            )
            assert first_task["project_id"] == second_task["project_id"] == owner["Orchard"]
            assert todos["Check release notes"]["project_id"] == owner["Harbor"]
            assert cells["project", owner["Harbor"]] == (-2, 1)
            assert cells["task", todos["Check release notes"]["id"]] == (-2, 1)
            assert cells["task", first_task["id"]] == origin
            assert origin == coords(initial)["project", owner["Orchard"]]
            q, r = cells["task", second_task["id"]]
            dq, dr = q - origin[0], r - origin[1]
            assert max(abs(dq), abs(dr), abs(dq + dr)) == 1

            # Focus still points at the new task, but empty land must not fall
            # back to that project.
            terminal.send("llllllllllll")
            terminal.send("n")
            terminal.wait(visible("Point the crosshair at a territory"), "empty crosshair rejects stale focus")
            assert "New task in" not in terminal.screen()
            assert ipc("snapshot")["todos"] == snapshot["todos"]

            terminal.send(b"\x1b[27u")
            terminal.wait(lambda screen: "Check the default target." not in screen, "dismissed task card")
            for _ in range(len(todos)):
                terminal.send("\t")
                if "Inspect options for nightly builds." in terminal.screen():
                    break
            assert "Inspect options for nightly builds." in terminal.screen(), "Tab selects saved task"
            count = terminal.ansi.count(b"_Ga=t")
            terminal.send("m")
            terminal.wait(lambda screen: "Minimap" not in screen, "minimap hidden")
            terminal.send("m")
            terminal.wait(visible("Minimap"), "minimap shown")
            terminal.send("l" * 80)
            terminal.wait(lambda screen: "Inspect options for nightly builds." not in screen, "card leaves with hex")
            assert terminal.ansi.count(b"_Ga=t") == count, "pan and overlay toggles should reuse textures"
            terminal.resize(40, 15)
            terminal.wait(lambda screen: "Minimap" not in screen and "p project" in screen, "compact resize")
            terminal.resize(100, 32)
            terminal.wait(visible("Minimap"), "minimap returns after resize")
            for _ in range(len(todos)):
                terminal.send("\t")
                if "Check the default target." in terminal.screen():
                    break
            assert "Check the default target." in terminal.screen(), "Tab recenters selected task"
            terminal.send(b"\x1b[61;1:1u")
            terminal.wait(visible("11.31x"), "maximum held zoom")
            terminal.send(b"\x1b[61;1:3u")
            assert "Check the default target." in terminal.screen(), "deep zoom retains the task card"
            terminal.quit("q")
            terminal.close()
            terminal = None

            shutdown()
            terminal = open_map()
            terminal.wait(visible("Minimap", "ORCH"), "territories after daemon restart")
            assert "Not started" not in terminal.screen(), "startup must not select a task"
            reopened = ipc("snapshot")
            assert coords(reopened) == cells
            assert reopened["projects"] == snapshot["projects"]
            assert reopened["todos"] == snapshot["todos"]
            # Leave Orchard focused and aim the crosshair at the Harbor task.
            for _ in range(len(todos)):
                terminal.send("\t")
                if "Inspect options for nightly builds." in terminal.screen():
                    break
            assert "Inspect options for nightly builds." in terminal.screen(), "select Orchard"
            terminal.send("hhhhhh")
            terminal.send("d")
            terminal.wait(visible("Delete task?", "Check release notes"), "confirm exact crosshair task")
            terminal.send("\r")
            assert ipc("snapshot")["todos"] == reopened["todos"], "Enter does not confirm deletion"
            terminal.send(b"\x1b[27u")
            terminal.wait(lambda screen: "Delete task?" not in screen, "cancel task deletion")
            assert ipc("snapshot")["todos"] == reopened["todos"], "Escape keeps the task"

            terminal.send("d")
            terminal.wait(visible("Delete task?", "Check release notes"), "request deletion again")
            terminal.send(b"\x1b[121;1:1u\x1b[121;1:2u\x1b[121;1:3u")
            terminal.wait(visible("Task deleted."), "delete after deliberate confirmation")
            deleted_id = todos["Check release notes"]["id"]
            remaining = ipc("snapshot")
            assert remaining["projects"] == reopened["projects"]
            assert remaining["todos"] == [t for t in reopened["todos"] if t["id"] != deleted_id]
            assert coords(remaining) == {key: cell for key, cell in cells.items()
                                         if key != ("task", deleted_id)}
            assert "Read the release notes." not in terminal.screen()
            terminal.send("d")
            terminal.wait(visible("Point the crosshair at a task"), "empty territory has no task to delete")

            terminal.quit("q")
        finally:
            if terminal is not None:
                terminal.close()
            shutdown()
    print("Kitty territories, no startup selection, crosshair deletion, cancellation, and restart passed")


if __name__ == "__main__":
    main()
