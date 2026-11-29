#!/usr/bin/env python3
"""Apply only the declared safe-Rust code-generation controls.

The output is an explicit fixture overlay, compiled at the original pipeline.rs
path by the measurement runner. No checks, I/O, state or error policy is changed.
"""

import argparse
from pathlib import Path
import re


def transform(source, mode):
    if mode not in ("borrow", "outline", "structure"):
        raise ValueError("unknown structural control: " + mode)
    if mode in ("borrow", "structure"):
        for name in ("at", "day", "initial"):
            before = "fn " + name + "(self,"
            if source.count(before) != 1:
                raise ValueError("expected exactly one value receiver: " + name)
            source = source.replace(before, "fn " + name + "(&self,", 1)
    if mode in ("outline", "structure"):
        for name in ("load_cache", "save_cache", "download"):
            pattern = re.compile(r"^( *)(fn " + name + r"\()", re.MULTILINE)
            matches = list(pattern.finditer(source))
            if len(matches) != 1:
                raise ValueError("expected exactly one function: " + name)
            match = matches[0]
            previous = source[:match.start()].splitlines()
            if previous and previous[-1].strip() == "#[inline(never)]":
                raise ValueError("outline control is already applied: " + name)
            source = pattern.sub(r"\1#[inline(never)]\n\1\2", source, count=1)
    return source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--mode", required=True, choices=("borrow", "outline", "structure"))
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    if args.source.resolve() == args.out.resolve():
        raise ValueError("write an explicit overlay; do not edit the source in place")
    args.out.write_text(transform(args.source.read_text(), args.mode))


if __name__ == "__main__":
    main()
