#!/usr/bin/env python3
"""Run the native settings fault fixture in NuttX with a fresh guest per case."""
import argparse
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from run import run_cases


def verify(text, status, mode):
    assert not any(marker in text for marker in ('PANIC', 'panicked at', 'Assertion failed')), text
    marker = f'PERSISTENCE_{mode.upper()}_PASS'
    assert len(re.findall(rf'(?m)^{marker} ', text.replace('\r', ''))) == 1, text
    assert re.findall(r'(?m)^NXRS_STATUS_([0-9]+)\s*$', status.replace('\r', '')) == ['0'], status


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('build', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--case', choices=('interrupt', 'corrupt', 'full'))
    args = parser.parse_args()
    kernel = args.build / 'nuttx/nuttx'
    flash = kernel.with_name('nuttx.merged.bin')
    cases = [args.case] if args.case else ['interrupt', 'corrupt', 'full']
    for mode in cases:
        run_cases(kernel, args.output / mode, [(mode, f'persistence_qualification {mode}')],
                  verify, esp32_image=flash, debug=False, terminal_case=(mode, b"user panic"))
