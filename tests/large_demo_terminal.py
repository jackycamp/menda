#!/usr/bin/env python3
"""Opt-in scale-demo interaction and isolation through the actual Rust terminal backend."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
import time
from production_terminal import BINARY, Terminal


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--term', choices=('xterm-kitty', 'xterm-256color'), default='xterm-kitty')
    parser.add_argument('--capture', type=Path)
    args = parser.parse_args()
    if args.capture:
        args.capture.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='menda-large-demo-', dir='/tmp') as directory:
        root = Path(directory)
        (root / 'home').mkdir()
        retained = root / 'retained-user-content'
        retained.write_bytes(b'Keep this original content\x00\xff')
        traps = root / 'traps'
        traps.mkdir()
        marker = root / 'unexpected-command'
        for name in ('git', 'codex', 'claude', 'mendad'):
            executable = traps / name
            executable.write_text(f'#!/bin/sh\necho {name} >> "{marker}"\nexit 1\n')
            executable.chmod(0o700)
        def files():
            return {str(item.relative_to(root)): item.read_bytes() if item.is_file() else None
                    for item in root.rglob('*')}
        baseline = files()
        # Every external command is a trap; the demo uses the built binary directly.
        previous_path = os.environ.get('PATH', '')
        os.environ['PATH'] = str(traps)
        terminal = None
        frames = []
        try:
            terminal = Terminal(root, root, None, demo_large=True, term_name=args.term, capture_ansi=True, initial_size=(80,24))
            def capture(name):
                terminal.drain(.15)
                frames.append(name)
                if args.capture:
                    (args.capture / (name + '.txt')).write_text(terminal.screen())
            terminal.wait(lambda screen: 'Large Demo' in screen and '24 projects / 480 tasks' in screen and 'MINIMAP' in screen, 'explicit large demo overview')
            for width, height in ((80,24), (110,38), (140,40), (234,66)):
                terminal.resize(width,height)
                terminal.wait(lambda screen: 'Large Demo' in screen and 'Surveyor' in screen, 'overview resize')
                capture(f'overview-{width}x{height}')
            project_before = terminal.screen().splitlines()[2:-4]
            terminal.send('g')
            terminal.wait(lambda screen: 'Moving tile' in screen, 'grab project territory')
            terminal.send('l')
            terminal.wait(lambda screen: screen.splitlines()[2:-4] != project_before, 'visible neighboring-cell project hop')
            capture('project-hop-preview')
            terminal.send(b'\x1b')
            terminal.wait(lambda screen: 'Map move cancelled' in screen, 'cancel project territory hop')
            assert terminal.screen().splitlines()[2:-4] == project_before, 'cancel changed project territory or source position'
            before = terminal.screen().splitlines()[2]
            started = time.monotonic()
            terminal.send('h')
            terminal.wait(lambda screen: screen.splitlines()[2] != before, 'responsive overview pan')
            assert time.monotonic() - started < 5, 'map did not handle pan promptly'
            terminal.send('\t')
            terminal.send(b'\x1b[H')
            terminal.wait(lambda screen: 'Image cards / work 02' in screen, 'stable task focus')
            capture('focused-task')
            terminal.send('=' * 14)
            terminal.wait(lambda screen: 'Fictional:' in screen, 'deep fictional session and output')
            for width, height in ((110,38), (80,24), (140,40), (234,66)):
                terminal.resize(width,height)
                terminal.wait(lambda screen: 'Fictional:' in screen, 'deep graph after resize')
                capture(f'deep-graph-{width}x{height}')
            terminal.send(b'\x1b[H')
            before = terminal.screen().splitlines()[2]
            terminal.send('g')
            terminal.wait(lambda screen: 'Moving tile' in screen, 'grab fixture task')
            terminal.send('l')
            terminal.send(b'\x1b')
            terminal.wait(lambda screen: 'Map move cancelled' in screen, 'cancel tentative fixture move')
            terminal.send(b'\x1b[H')
            assert terminal.screen().splitlines()[2] == before, 'cancel changed the saved demo position'
            terminal.send('g')
            terminal.send('l')
            terminal.send('g')
            terminal.wait(lambda screen: 'Demo position changed in memory' in screen, 'place fixture task in memory')
            terminal.send(b'\x1b[H')
            assert terminal.screen().splitlines()[2] != before, 'Home did not focus moved fixture task'
            terminal.send('\r')
            terminal.wait(lambda screen: 'Results:' in screen and 'Fictional session' in screen, 'inspect fictional graph node')
            capture('fictional-node-details')
            terminal.send(b'\x1b[C')
            terminal.wait(lambda screen: 'Results:' in screen and 'Fictional output' in screen, 'navigate fictional node identity')
            capture('next-fictional-node-details')
            terminal.send(b'\x1b')
            terminal.wait(lambda screen: 'Surveyor' in screen and 'Results:' not in screen, 'return to same map')
            terminal.quit()
            assert not marker.exists(), 'demo launched Git, daemon, or provider command'
            assert files() == baseline, 'demo created or modified application/repository files'
            for match in re.finditer(rb'\x1b\[([0-9;]*)m', terminal.ansi):
                numbers = [int(value or b'0') for value in match.group(1).split(b';')]
                assert not any(30 <= value <= 38 or 40 <= value <= 48 or 90 <= value <= 107 for value in numbers), 'nondefault color SGR emitted'
            if args.capture:
                (args.capture / 'terminal.ansi').write_bytes(terminal.ansi)
                (args.capture / 'manifest.json').write_text(json.dumps({
                    'evidence': 'Captured PTY cells and ANSI, not a native terminal screenshot',
                    'mode': 'explicit fictional large demo', 'term': args.term,
                    'binary_sha256': hashlib.sha256(BINARY.read_bytes()).hexdigest(),
                    'projects': 24, 'tasks': 480, 'frames': frames,
                    'external_commands_invoked': False, 'application_files_created': False,
                }, indent=2))
            print(f'Large demo PTY passed ({args.term}): counts, overview/pan/zoom, fictional graph/output, stable focus, grab/place/cancel, resize, monochrome ANSI, isolation, terminal restoration')
        finally:
            os.environ['PATH'] = previous_path
            if terminal is not None:
                terminal.close()


if __name__ == '__main__':
    main()
