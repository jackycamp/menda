#!/usr/bin/env python3
"""Surveyor with real saved simulated visits, two frontends, and isolated application data."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
from production_terminal import Terminal, BINARY


def main():
    parser=argparse.ArgumentParser()
    parser.add_argument('--capture',type=Path)
    parser.add_argument('--term',default='xterm-kitty',choices=('xterm-kitty','xterm-256color'))
    args=parser.parse_args()
    if args.capture:args.capture.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='menda-surveyor-',dir='/tmp') as tmp:
        root=Path(tmp);(root/'home').mkdir();data=root/'data';data.mkdir(mode=0o700)
        repos=[root/'images',root/'menda']
        def git(repo,*argv):return subprocess.check_output(['git','-C',str(repo),*argv])
        for repo in repos:
            repo.mkdir();git(repo,'init','--quiet','--initial-branch=main')
            git(repo,'-c','user.name=Fixture','-c','user.email=fixture@example.invalid','-c','core.hooksPath=/dev/null','-c','commit.gpgsign=false','commit','--quiet','--allow-empty','-m','Initial')
            (repo/'user-notes').write_text('Keep this dirty content.\n')
        before=[(git(repo,'status','--porcelain=v1'),git(repo,'for-each-ref'),git(repo,'worktree','list','--porcelain')) for repo in repos]
        marker=root/'unexpected-provider'
        trap=root/'provider-trap';trap.write_text(f'#!/bin/sh\ntouch "{marker}"\nexit 1\n');trap.chmod(0o700)
        (data/'menda.conf').write_text(f'agent codex command "{trap}"\nagent claude command "{trap}"\n')
        terminals=[]
        def call(kind,**fields):
            message=dict(version=8,kind=kind,request_id=f'check-{time.monotonic_ns()}',**fields)
            result=subprocess.run([str(BINARY),'--simulate','--data-dir',str(data),'ipc'],input=json.dumps(message)+'\n',text=True,capture_output=True,timeout=15)
            assert result.returncode==0,(result.stdout,result.stderr)
            response=json.loads(result.stdout)
            assert response['kind']!='error',response
            return response
        def wait_task(task_id,status,revision=0):
            deadline=time.monotonic()+18
            while time.monotonic()<deadline:
                value=call('get_todo',id=task_id)['todo']
                if value['status']==status and value['revision']>revision:return value
                for terminal in terminals:terminal.drain(.02)
            raise AssertionError((status,value))
        def launch():
            terminal=Terminal(root,repos[0],data,simulation=True,term_name=args.term)
            terminals.append(terminal);terminal.wait(lambda screen:'Surveyor' in screen,'map startup')
            return terminal
        def position(target):
            return next(value for value in call('get_layout')['placements'] if value['target']==target)
        def capture(terminal,name):
            terminal.drain(.25)
            if args.capture:(args.capture/(name+'.txt')).write_text(terminal.screen())
        try:
            saved=call('create_todo',draft=dict(repo_path=str(repos[0]),title='Image cards',objective='Show image previews and retain imported cards',acceptance='Import and relaunch checks are described'))['change']['todo']
            call('create_todo',draft=dict(repo_path=str(repos[1]),title='Session registration',objective='Register a terminal lead',acceptance='Stable identity'))
            call('start',id=saved['id'],expected_revision=saved['revision'],scenario='happy')
            ready=wait_task(saved['id'],'needs_review')
            call('request_changes',id=saved['id'],expected_revision=ready['revision'],feedback='Retain the review feedback loop')
            ready=wait_task(saved['id'],'needs_review',ready['revision'])
            history=call('get_history',id=saved['id'])['attempts']
            assert len(history)>4,'need actual repeated visits'
            first=launch();second=launch()
            first.wait(lambda screen:'Image cards' in screen,'selected saved task')
            first.send('\t\t') # Cycle back to the first saved task, then explicitly focus it.
            first.send('h') # Pan locally, then recenter with the explicit focus command.
            first.send(b'\x1b[H')
            # Home is CSI H in the standard terminal mode.
            # Starting zoom is zero; save representative intermediate world zoom frames.
            for tick in range(33):
                if tick:first.send('=')
                if tick in (8,16,24,32):
                    for width,height in ((110,38),(80,24),(140,40),(234,66)):
                        first.resize(width,height);first.drain(.2)
                        first.wait(lambda screen:'Surveyor' in screen,'resized map frame')
                        capture(first,f'{args.term}-zoom-{tick}-{width}x{height}')
            first.wait(lambda screen:'Simulation result' in screen or 'Simulated session' in screen,'deep stored simulation result')
            second.send(b'\x1b[H')
            def visible_tile(terminal):
                for y,row in enumerate(terminal.screen().splitlines()[4:-4],4):
                    x=row[:terminal.width-24].find('Image cards')
                    if x>=0:return x,y
                return None
            second.wait(lambda screen:visible_tile(second) is not None,'second frontend tile before move')
            old_visible=visible_tile(second)
            task_target={'kind':'task','id':saved['id']};old=position(task_target)
            first.send('-'*24);first.send('g');first.send(b'\x1b[C');first.send('g')
            deadline=time.monotonic()+8
            while time.monotonic()<deadline:
                changed=position(task_target)
                if changed['revision']>old['revision']:break
                first.drain(.05)
            else:raise AssertionError('layout was not saved')
            assert changed['x']==old['x']+5
            second.wait(lambda screen:visible_tile(second)==(old_visible[0]+1,old_visible[1]),'second frontend receives the saved placement')
            assert call('get_todo',id=saved['id'])['todo']==ready,'moving layout changed task lifecycle'
            second.send('ll');camera_before=second.screen().splitlines()[2]
            second.drain(.5)
            assert second.screen().splitlines()[2]==camera_before,'remote layout moved another camera'
            first.send('g');first.send('l');first.send(b'\x1b')
            assert position(task_target)==changed,'cancelled grab persisted'
            old_pid=call('ping')['pid'];call('shutdown')
            deadline=time.monotonic()+15
            while time.monotonic()<deadline:
                try:
                    if call('ping')['pid']!=old_pid:break
                except (OSError,subprocess.SubprocessError,AssertionError):pass
                first.drain(.1);second.drain(.1)
            else:raise AssertionError('private daemon did not restart')
            assert position(task_target)==changed,'saved placement lost after restart'
            first.send('\r');first.wait(lambda screen:'Results:' in screen,'existing task details')
            first.send(b'\x1b');first.wait(lambda screen:'Surveyor' in screen,'return to same map')
            first.quit();second.quit()
            assert not marker.exists(),'map invoked a provider'
            after=[(git(repo,'status','--porcelain=v1'),git(repo,'for-each-ref'),git(repo,'worktree','list','--porcelain')) for repo in repos]
            assert after==before,'map navigation or simulation changed a repository'
            assert all((repo/'user-notes').read_bytes()==b'Keep this dirty content.\n' for repo in repos),'map changed user file bytes'
            if args.capture:
                (args.capture/'history.json').write_text(json.dumps(history,indent=2))
                (args.capture/'manifest.json').write_text(json.dumps({'evidence':'Captured PTY cells, not a native terminal screenshot','term':args.term,'binary_sha256':hashlib.sha256(BINARY.read_bytes()).hexdigest(),'task_id':saved['id'],'history_visits':len(history),'mode':'simulation','providers_invoked':False},indent=2))
            print(f'Surveyor PTY passed ({args.term}): stored visits, fine zoom, output, move/cancel, two clients, restart, lifecycle preservation, repository isolation, terminal restoration')
        finally:
            for terminal in terminals:terminal.close()
            if (data/'run/menda.sock').exists():
                try:call('shutdown')
                except (OSError,subprocess.SubprocessError,AssertionError):pass


if __name__=='__main__':main()
