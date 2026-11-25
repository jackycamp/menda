#!/usr/bin/env python3
"""Explicit opt-in actual Codex TUI acceptance; uses native auth without copying credentials."""
import argparse
from checkout_terminal import main
parser=argparse.ArgumentParser()
parser.add_argument('--mode',choices=['current','new'],default='current')
args=parser.parse_args()
main(args.mode,live=True,close_during=args.mode=='new')
