#!/usr/bin/env python3
"""Opt-in isolated PTY latency probe; ANSI parsing runs only after each timed window."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import select
import statistics
import tempfile
import time
import production_terminal as pt

FRAME_END = b'\x1b[?25l'  # Ratatui's cursor-hide command follows each completed draw.
CAMERA = re.compile(r'Surveyor\s+([0-9.]+)x\s+\((-?\d+),(-?\d+)\)')


class Output:
    def __init__(self):
        self.raw = bytearray()
        self.first = self.last = None
        self.frames = []
        self.carry = b''

    def read(self, terminal):
        try:
            data = os.read(terminal.master, 262144)
        except OSError as error:
            raise RuntimeError('PTY read failed before validated frame completion') from error
        if not data:
            raise RuntimeError('PTY closed before frame completion')
        now = time.perf_counter()
        if self.first is None:
            self.first = now
        self.last = now
        self.raw.extend(data)
        chunk = self.carry + data
        self.frames.extend([now] * chunk.count(FRAME_END))
        self.carry = chunk[-(len(FRAME_END) - 1):]

    def parse_after_timing(self, terminal):
        terminal.pending += terminal.decoder.decode(bytes(self.raw))
        terminal.parse()


def receive(terminal, timeout, quiet):
    output = Output()
    deadline = time.perf_counter() + timeout
    while time.perf_counter() < deadline:
        if select.select([terminal.master], [], [], .001)[0]:
            output.read(terminal)
        elif output.last is not None and time.perf_counter() - output.last >= quiet:
            break
    if not output.frames:
        raise RuntimeError('No supported frame-end marker ESC[?25l; latency cannot be measured')
    return output


def camera(terminal):
    match = CAMERA.search(terminal.screen().splitlines()[2])
    if not match:
        raise RuntimeError('Completed frame has no recognizable camera header')
    return match.group(1), int(match.group(2)), int(match.group(3))


def key_frame(terminal, key, timeout, quiet):
    start = time.perf_counter()
    os.write(terminal.master, key)
    output = receive(terminal, timeout, quiet)
    end = output.frames[-1]
    if len(output.frames) != 1:
        raise RuntimeError(f'Expected one draw per single key, observed {len(output.frames)}')
    # All timestamps are captured before running the cell parser.
    sample = {'first_byte_ms': (output.first-start)*1000, 'frame_ms': (end-start)*1000,
              'last_byte_ms': (output.last-start)*1000, 'bytes': len(output.raw)}
    output.parse_after_timing(terminal)
    return sample


def summary(values):
    values = sorted(values)
    return {'p50': statistics.median(values), 'p95': values[math.ceil(.95*len(values))-1],
            'max': max(values)}


def burst(terminal, keys, rate, timeout, quiet, scale):
    before = camera(terminal)
    output = Output()
    start = time.perf_counter()
    sent = 0
    last_sent = first_sent = None
    deadline = start + keys/rate + timeout
    while time.perf_counter() < deadline:
        now = time.perf_counter()
        if sent < keys and now >= start + sent/rate:
            stamp = time.perf_counter()
            os.write(terminal.master, b'l')
            first_sent = stamp if first_sent is None else first_sent
            last_sent = stamp
            sent += 1
        if select.select([terminal.master], [], [], .001)[0]:
            output.read(terminal)
        if len(output.frames) > sent:
            raise RuntimeError('Unexpected extra draws invalidate the frame-count timing')
        if sent == keys and len(output.frames) == keys and time.perf_counter()-output.last >= quiet:
            break
    if sent != keys or len(output.frames) != keys:
        raise RuntimeError(f'Burst incomplete: sent {sent}/{keys}, frames {len(output.frames)}')
    result = {'keys': keys, 'rate_hz': rate, 'frames': len(output.frames), 'bytes': len(output.raw),
              'last_key_to_final_frame_ms': (output.frames[-1]-last_sent)*1000,
              'last_key_to_last_byte_ms': (output.last-last_sent)*1000,
              'input_duration_ms': (last_sent-first_sent)*1000}
    output.parse_after_timing(terminal)
    after = camera(terminal)
    expected = before[1] + keys*3/scale
    if after[0] != before[0] or after[2] != before[2] or abs(after[1]-expected) > 1.01:
        raise RuntimeError(f'Burst final camera disagrees with {keys} pan keys: {before} -> {after}')
    result['camera_before'] = before
    result['camera_after'] = after
    return result


def positive(value):
    number = int(value)
    if number <= 0:
        raise argparse.ArgumentTypeError('must be positive')
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=pt.BINARY)
    parser.add_argument('--mode', choices=('demo', 'demo-large'), default='demo-large')
    parser.add_argument('--size', default='234x66')
    parser.add_argument('--scene', choices=('overview', 'focus', 'deep'), default='deep')
    parser.add_argument('--term', choices=('xterm-kitty', 'xterm-256color'), default='xterm-kitty')
    parser.add_argument('--samples', type=positive, default=24)
    parser.add_argument('--burst-keys', type=positive, default=30)
    parser.add_argument('--burst-rate', type=positive, default=30)
    parser.add_argument('--burst-trials', type=positive, default=4)
    parser.add_argument('--timeout', type=positive, default=15)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--max-p95-ms', type=float)
    parser.add_argument('--max-backlog-ms', type=float)
    args = parser.parse_args()
    try:
        width, height = map(int, args.size.split('x'))
    except ValueError:
        parser.error('--size must be WIDTHxHEIGHT')
    if width < 60 or height < 22:
        parser.error('requires at least60x22')
    pt.BINARY = args.binary.resolve()
    binary_hash = hashlib.sha256(pt.BINARY.read_bytes()).hexdigest()
    quiet = .02
    result = {'evidence': 'Raw PTY timing, not native terminal appearance',
              'binary': str(pt.BINARY), 'binary_sha256': binary_hash, 'mode': args.mode,
              'scene': args.scene, 'size': [width,height], 'term': args.term,
              'sample_count': args.samples, 'clock': 'perf_counter', 'p95_method': 'nearest rank',
              'frame_end': 'ESC[?25l validated against completed camera updates',
              'ansi_parser_in_timed_window': False, 'settle_quiet_ms': quiet*1000}
    with tempfile.TemporaryDirectory(prefix='menda-navigation-latency-', dir='/tmp') as directory:
        root = Path(directory)
        (root/'home').mkdir()
        (root/'retained-content').write_bytes(b'Original bytes\x00\xff')
        traps = root/'traps'
        traps.mkdir()
        marker = root/'unexpected-command'
        for name in ('git','codex','claude','mendad'):
            command = traps/name
            command.write_text(f'#!/bin/sh\necho {name} >> "{marker}"\nexit 1\n')
            command.chmod(0o700)
        def files():
            return {str(p.relative_to(root)): p.read_bytes() if p.is_file() else None for p in root.rglob('*')}
        baseline = files()
        old_path = os.environ.get('PATH','')
        terminal = None
        try:
            os.environ['PATH'] = str(traps)
            terminal = pt.Terminal(root,root,None,demo=args.mode=='demo',demo_large=args.mode=='demo-large',
                                   initial_size=(width,height),term_name=args.term)
            startup = receive(terminal,args.timeout,quiet)
            startup.parse_after_timing(terminal)
            if 'Surveyor' not in terminal.screen() or 'Demo' not in terminal.screen():
                raise RuntimeError('Demo startup did not complete')
            setup = [] if args.scene=='overview' else [b'\t',b'\x1b[H']
            if args.scene=='deep':
                setup += [b'=']*14
            for key in setup:
                key_frame(terminal,key,args.timeout,quiet)
            origin = camera(terminal)
            key_frame(terminal,b'l',args.timeout,quiet)
            moved = camera(terminal)
            key_frame(terminal,b'h',args.timeout,quiet)
            if camera(terminal) != origin:
                raise RuntimeError('Calibration reverse pan did not restore the camera')
            candidates = [tick for tick in range(-64,41)
                          if (f'{.125*2**(tick/8):.4f}' if .125*2**(tick/8)<.01 else f'{.125*2**(tick/8):.2f}') == origin[0]
                          and abs(moved[1]-origin[1]-3/(.125*2**(tick/8))) <= 1.01]
            if len(candidates) != 1:
                raise RuntimeError(f'Cannot validate exact camera scale: candidates {candidates}')
            scale = .125*2**(candidates[0]/8)
            result['zoom_tick'] = candidates[0]
            result['actual_scale'] = scale
            samples = []
            for index in range(args.samples):
                before = camera(terminal)
                sample = key_frame(terminal,b'l' if index%2==0 else b'h',args.timeout,quiet)
                after = camera(terminal)
                expected = origin[1] + (3/scale if index%2==0 else 0)
                if after[0] != origin[0] or after[2] != origin[2] or abs(after[1]-expected)>1.01 or after[1]==before[1]:
                    raise RuntimeError(f'Single-key camera failed validation: {before} -> {after}')
                samples.append(sample)
            result['samples'] = samples
            result['single_key'] = {name: summary([s[name] for s in samples]) for name in samples[0]}
            trials = []
            for _ in range(args.burst_trials):
                trials.append(burst(terminal,args.burst_keys,args.burst_rate,args.timeout,quiet,scale))
                # Reset outside measurement, keeping overview scale and avoiding hidden camera drift.
                for _ in range(args.burst_keys):
                    key_frame(terminal,b'h',args.timeout,quiet)
                if camera(terminal) != trials[-1]['camera_before']:
                    raise RuntimeError('Burst reset did not restore the camera')
            result['bursts'] = trials
            result['burst_backlog_ms'] = summary([trial['last_key_to_final_frame_ms'] for trial in trials])
            terminal.quit()
            if marker.exists() or files() != baseline:
                raise RuntimeError('Demo invoked an external command or modified isolated files')
            if hashlib.sha256(pt.BINARY.read_bytes()).hexdigest() != binary_hash:
                raise RuntimeError('Binary changed during measurement')
        finally:
            os.environ['PATH'] = old_path
            if terminal is not None:
                terminal.close()
    if args.output:
        args.output.parent.mkdir(parents=True,exist_ok=True)
        args.output.write_text(json.dumps(result,indent=2))
    print(json.dumps(result,indent=2))
    if args.max_p95_ms is not None and result['single_key']['frame_ms']['p95'] > args.max_p95_ms:
        raise SystemExit('single-key p95 exceeds the explicit threshold')
    if args.max_backlog_ms is not None and result['burst_backlog_ms']['max'] > args.max_backlog_ms:
        raise SystemExit('burst backlog exceeds the explicit threshold')


if __name__ == '__main__':
    main()
