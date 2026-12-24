"""Check worker peak RSS at two lengths of the same rotating SVG workload."""
import argparse
import hashlib
import os
import subprocess
import sys
from pathlib import Path

from bench_java import CASES, RUST, check, request


def measure(binary, count):
    with subprocess.Popen([binary, 'worker'], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as worker:
        for index in range(count):
            name, template, fmt = CASES[index % 3]
            number = 1000000 + index
            _, data = request(worker, 'rust', fmt, template.replace('ID', str(number)))
            check(data, fmt, number, name)
        worker.stdin.close()
        _, status, usage = os.wait4(worker.pid, 0)
        worker.returncode = os.waitstatus_to_exitcode(status)
        if worker.returncode:
            raise subprocess.CalledProcessError(worker.returncode, worker.args)
        return usage.ru_maxrss / (1048576 if sys.platform == 'darwin' else 1024)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=RUST)
    parser.add_argument('--counts', type=int, nargs='+', default=[300, 10000])
    args = parser.parse_args()
    print(args.binary, hashlib.sha256(args.binary.read_bytes()).hexdigest(), flush=True)
    for size in args.counts:
        print(f'{size} SVGs, peak RSS {measure(args.binary, size):.2f} MiB', flush=True)
