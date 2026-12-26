#!/usr/bin/env python3
"""Extract synchronized wrist inputs and ECG window labels from PPG-DaLiA."""
import argparse
import csv
import hashlib
from pathlib import Path
import pickle
import zipfile

import numpy as np


class DatasetUnpickler(pickle.Unpickler):
    def find_class(self, module, name):
        if (module, name) not in {
            ('numpy.core.multiarray', '_reconstruct'),
            ('numpy.core.multiarray', 'scalar'),
            ('numpy', 'ndarray'),
            ('numpy', 'dtype'),
        }:
            raise ValueError(f'unexpected dataset type: {module}.{name}')
        return super().find_class(module, name)


def read_subject(stream):
    digest = hashlib.file_digest(stream, 'sha256').hexdigest()
    stream.seek(0)
    data = DatasetUnpickler(stream, encoding='latin1').load()
    wrist = data['signal']['wrist']
    return wrist['ACC'], wrist['BVP'].reshape(-1), data['activity'].reshape(-1), data['label'].reshape(-1), digest


def write_replay(output, acc, bvp, activity, labels):
    if (len(bvp) < 512
            or acc.shape != ((len(bvp) + 1) // 2, 3)
            or len(activity) != (len(bvp) + 15) // 16
            or len(labels) != max(0, (len(bvp) - 512) // 128 + 1)):
        raise ValueError('unexpected synchronized sample or window counts')
    if not np.all((activity >= 0) & (activity <= 8) & (activity == np.floor(activity))):
        raise ValueError('invalid activity labels')
    if not np.all(np.isfinite(labels) & (labels > 0)):
        raise ValueError('invalid ECG reference')
    # The synchronized pickle stores wrist acceleration in g, at 1/64 g
    # resolution. The HAL contract uses m/s². Keep the signed BVP unchanged.
    acc = acc * 9.80665
    with output.open('w', newline='') as stream:
        writer = csv.writer(stream)
        writer.writerow(('sequence', 'bvp', 'ax', 'ay', 'az', 'activity', 'reference_bpm'))
        for i, value in enumerate(bvp):
            axes = acc[i // 2] if i % 2 == 0 else ('', '', '')
            category, reference = '', ''
            if i >= 511 and (i - 511) % 128 == 0:
                window = activity[(i - 511) // 16:i // 16 + 1]
                # A window that spans activities belongs to transitions.
                category = int(window[0]) if np.all(window == window[0]) else 0
                reference = labels[(i - 511) // 128]
            writer.writerow((i, value, *axes, category, reference))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('input', type=Path, help='Extracted subject .pkl or inner data.zip')
    parser.add_argument('--subject', required=True, choices=[f'S{i}' for i in range(1, 16)])
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists() and args.out.samefile(args.input):
        parser.error('output must differ from input dataset')
    if args.input.suffix == '.zip':
        with zipfile.ZipFile(args.input) as archive, archive.open(
            f'PPG_FieldStudy/{args.subject}/{args.subject}.pkl'
        ) as stream:
            acc, bvp, activity, labels, digest = read_subject(stream)
    else:
        if args.input.name != f'{args.subject}.pkl':
            parser.error('input filename must match --subject')
        with args.input.open('rb') as stream:
            acc, bvp, activity, labels, digest = read_subject(stream)
    write_replay(args.out, acc, bvp, activity, labels)
    print(f'{args.subject}: {len(acc)} acceleration, {len(bvp)} optical, '
          f'{len(labels)} ECG windows; subject SHA-256 {digest}')


if __name__ == '__main__':
    main()
