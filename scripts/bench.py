"""Benchmark the release binary over loopback HTTP/1.1 using only Python stdlib."""
import os
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
from math import ceil
from pathlib import Path
from statistics import median
from subprocess import Popen, PIPE
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
ENGINE = os.environ.get('ENGINE','plantuml')
SOURCE = {
    'plantuml': (ROOT / 'examples/sequence.puml').read_bytes(),
    'mermaid': (ROOT / 'examples/flow.mmd').read_bytes().replace(b'Client',b'Client1024'),
    'graphviz': (ROOT / 'examples/pipeline.dot').read_bytes().replace(b'Source',b'Source1024'),
    'd2': (ROOT / 'examples/infra.d2').read_bytes().replace(b'request',b'request1024'),
    'cloud': (ROOT / 'examples/cloud.puml').read_bytes().replace(b'Web',b'Web1024'),
}[ENGINE]
ROUTE = 'plantuml' if ENGINE == 'cloud' else ENGINE
WORKERS = 4


def request(conn, fmt, suffix, expected):
    data = SOURCE.replace(b'1024', suffix)
    start = perf_counter()
    conn.request('POST', f'/{ROUTE}/{fmt}', data, {'Content-Type': 'text/plain'})
    response = conn.getresponse()
    content = response.read()
    elapsed = 1000 * (perf_counter() - start)
    magic = {'svg': b'<svg', 'png': b'\x89PNG\r\n\x1a\n', 'pdf': b'%PDF-'}[fmt]
    if (response.status != 200 or response.getheader('X-Cache') != expected
            or not content.startswith(magic)):
        raise RuntimeError((response.status, response.getheaders(), content[:100]))
    return elapsed


def benchmark(port, fmt, cached):
    count = 4000 if cached else 400
    expected = 'HIT' if cached else 'MISS'

    def batch(n):
        conn = HTTPConnection('127.0.0.1', port, timeout=15)
        try:
            return [request(conn, fmt, b'1024' if cached else str(i+2000).encode(), expected)
                    for i in range(n, count, WORKERS)]
        finally:
            conn.close()

    start = perf_counter()
    with ThreadPoolExecutor(WORKERS) as pool:
        times = sorted(t for group in pool.map(batch, range(WORKERS)) for t in group)
    rate = count / (perf_counter() - start)
    print(f'{fmt} {expected:4} n={count:4} {rate:8.1f} req/s  '
          f'p50={median(times):7.3f} ms  p95={times[ceil(count*.95)-1]:7.3f} ms')


def main():
    binary = ROOT / os.environ.get('RKROKI', 'target/release/rkroki')
    with Popen([binary, 'serve', '--listen', '127.0.0.1:0', '--jobs', str(WORKERS)]
               + os.getenv('SERVE_ARGS', '').split(),
               stderr=PIPE, text=True) as server:
        try:
            line = server.stderr.readline().strip()
            print(ENGINE, line)
            if not line.startswith('rkroki http://127.0.0.1:'):
                raise RuntimeError('server did not start')
            port = int(line.split()[1].rsplit(':', 1)[1])
            for fmt in os.getenv('FORMATS','svg png pdf').split():
                conn = HTTPConnection('127.0.0.1', port, timeout=15)
                first = request(conn, fmt, b'1024', 'MISS')
                conn.close()
                print(f'{fmt} first request {first:.3f} ms')
                benchmark(port, fmt, False)
                benchmark(port, fmt, True)
        finally:
            server.terminate()


if __name__ == '__main__':
    main()
