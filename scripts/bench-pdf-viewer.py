#!/usr/bin/env python3
"""Measure the compiled Linux native PDF regression harness with synthetic input."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess


def worker_stamp(worker):
    stat = worker.stat()
    return stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--harness', type=Path, required=True)
    parser.add_argument('--worker', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--iterations', type=int, default=5)
    args = parser.parse_args()
    if not 1 <= args.iterations <= 30:
        parser.error('Choose between 1 and 30 fresh runs.')
    worker = args.worker.resolve(strict=True)
    harness = args.harness.resolve(strict=True)
    stamp = worker_stamp(worker)
    with worker.open('rb') as binary:
        worker_hash = hashlib.file_digest(binary, 'sha256').hexdigest()
    env = dict(os.environ, HEDIT_PDF_TEST_WORKER=str(worker), HEDIT_PDF_BENCHMARK='1')
    samples = []
    for _ in range(args.iterations):
        run = subprocess.run([harness], env=env, text=True, capture_output=True, timeout=40)
        if run.returncode:
            parser.exit(1, run.stdout + run.stderr)
        try:
            unchanged = worker_stamp(worker) == stamp
        except FileNotFoundError:
            unchanged = False
        if not unchanged:
            parser.exit(1, 'PDF worker changed during the benchmark. Run it again after building.\n')
        samples.append(next(json.loads(line) for line in run.stdout.splitlines()
                            if line.startswith('{"open_us"')))
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(json.dumps({
        'worker_sha256': worker_hash,
        'platform': platform.platform(),
        'fixture': 'generated four-page geometry document',
        'medians_us': {key: int(statistics.median(sample[key] for sample in samples))
                       for key in ('open_us', 'first_tile_us', 'warm_tile_p50_us', 'warm_tile_p95_us')},
        'samples': samples,
    }, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
