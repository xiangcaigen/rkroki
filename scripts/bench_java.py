#!/usr/bin/env python3
"""Compare local release rkroki and PlantUML, excluding HTTP and image caches."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
from statistics import median
import struct
import subprocess as sp
import sys
import tempfile
from time import perf_counter_ns
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'target/release/rkroki'
SEQ = (ROOT / 'examples/sequence.puml').read_text().replace('#1024', '#ID')
ACT = (ROOT / 'examples/activity.puml').read_text().replace('Receive request', 'Receive request #ID')
LONG = '@startuml\ntitle Batch #ID\n' + ''.join(
    f'P{i%8} -> P{(i+1)%8}: message {i:02d}\n' for i in range(64)) + '@enduml\n'
CASES = [('sequence', SEQ, 'svg'), ('activity', ACT, 'svg'),
         ('long', LONG, 'svg'), ('sequence', SEQ, 'png')]


def check(data, fmt, number, name):
    if fmt == 'png':
        if not data.startswith(b'\x89PNG\r\n\x1a\n') or not data.endswith(b'IEND\xaeB`\x82'):
            raise ValueError('invalid PNG')
        size = struct.unpack('>II', data[16:24])
        if min(size) < 150:
            raise ValueError(size)
        return size
    svg = ET.fromstring(data)
    texts = [''.join(n.itertext()) for n in svg.findall('.//{*}text')]
    labels = {'sequence': ['订单查询', '数据库', '返回订单明细', '200 OK'],
              'activity': ['Read image', 'Return image', 'Render diagram'],
              'long': [f'message {i:02d}' for i in range(64)]}[name]
    if (svg.tag.split('}')[-1] != 'svg' or not set(labels).issubset(texts)
            or f'#{number}' not in ' '.join(texts) or 'Syntax Error' in ' '.join(texts)):
        raise ValueError(texts[:15])
    return svg.attrib['viewBox']


def request(worker, lang, fmt, source):
    if lang == 'rust':
        body = json.dumps(['plantuml', fmt, source], ensure_ascii=False).encode()
    else:
        body = bytes([int(fmt == 'png')]) + source.encode()
    packet = struct.pack('>I', len(body)) + body
    start = perf_counter_ns()
    worker.stdin.write(packet)
    worker.stdin.flush()
    status, length = struct.unpack('>BI', worker.stdout.read(5))
    image = worker.stdout.read(length)
    elapsed = perf_counter_ns() - start
    if status or len(image) != length:
        raise RuntimeError((status, length, image[:100]))
    return elapsed, image


def metrics(samples):
    return {'n': len(samples), 'p50_ms': median(samples)/1e6,
            'p95_ms': sorted(samples)[math.ceil(.95*len(samples))-1]/1e6,
            'images_per_s': 1e9 * len(samples)/sum(samples)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--jar', type=Path, default=ROOT/'.tools/plantuml-1.2026.9.jar')
    parser.add_argument('--out', type=Path, default=ROOT/'verification/java')
    parser.add_argument('--warmup', type=int, default=300)
    parser.add_argument('--rounds', type=int, default=4)
    parser.add_argument('--count', type=int, default=150)
    parser.add_argument('--cold', type=int, default=9)
    args = parser.parse_args()
    out = args.out
    out.mkdir(parents=True, exist_ok=True)
    java_bin = Path(os.environ['JAVA_HOME'])/'bin' if 'JAVA_HOME' in os.environ else Path('.')
    java = [str(java_bin/'java'), '-Djava.awt.headless=true']
    files = [RUST, args.jar, Path(__file__), ROOT/'scripts/PlantumlWorker.java']
    results = {'environment': platform.platform(), 'python': sys.version,
               'args': vars(args), 'sha256': {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in files},
               'versions': [], 'data': {}, 'sizes': {}, 'worker_peak_MiB': {}}
    for cmd in [[str(RUST), '--version'], java+['-version'], java+['-jar',str(args.jar),'-version']]:
        info = sp.run(cmd, stdout=sp.PIPE, stderr=sp.STDOUT, text=True)
        # PlantUML -version also probes Graphviz, unused in these cases.
        if not (info.returncode == 16 and 'Dot executable does not exist' in info.stdout):
            info.check_returncode()
        results['versions'].append(dict(cmd=cmd, status=info.returncode, output=info.stdout))
    cold = {'rust': [str(RUST), 'render', '-f', 'svg'],
            'java': java+['-jar', str(args.jar), '-pipe', '-tsvg']}
    with tempfile.TemporaryDirectory() as classes:
        compile_cmd = [str(java_bin/'javac'), '-cp', str(args.jar), '-d', classes, str(files[-1])]
        sp.run(compile_cmd, check=True)
        hot = {'rust': [str(RUST), 'worker'],
               'java': java+['-cp', classes+os.pathsep+str(args.jar), 'PlantumlWorker']}
        results['commands'] = {'compile':compile_cmd, 'cold':cold, 'hot':hot}
        samples = results['data']['cold-svg'] = {lang: [] for lang in cold}
        for i in range(args.cold):
            number = 10000+i
            source = SEQ.replace('ID', str(number)).encode()
            for lang in list(cold)[::(-1)**i]:
                start = perf_counter_ns()
                image = sp.check_output(cold[lang], input=source, timeout=20)
                samples[lang].append(perf_counter_ns()-start)
                check(image, 'svg', number, 'sequence')
        print('cold-svg', {k: metrics(v) for k,v in samples.items()}, flush=True)
        with sp.Popen(hot['java'], stdin=sp.PIPE, stdout=sp.PIPE) as jvm, \
             sp.Popen(hot['rust'], stdin=sp.PIPE, stdout=sp.PIPE) as rust:
            workers = {'rust': rust, 'java': jvm}
            for case_index, (name, template, fmt) in enumerate(CASES):
                key = f'{name}-{fmt}'
                samples = results['data'][key] = {lang: [] for lang in hot}
                hashes = {lang: set() for lang in hot}
                for r in range(-1, args.rounds):
                    for lang in list(hot)[::(-1)**((r+case_index)%2)]:
                        count = args.warmup if r < 0 else args.count
                        for i in range(count):
                            number = 20000 + case_index*10000 + r*args.count + i if r >= 0 else 70000+case_index*10000+i
                            source = template.replace('ID', str(number))
                            ns, image = request(workers[lang], lang, fmt, source)
                            size = check(image, fmt, number, name)
                            if r < 0:
                                continue
                            samples[lang].append(ns)
                            hashes[lang].add(hashlib.sha256(image).digest())
                            if i == r == 0:
                                (out/f'{name}-{lang}.{fmt}').write_bytes(image)
                                (out/f'{key}.puml').write_text(source)
                                results['sizes'][key+'-'+lang] = size
                if any(len(hashes[k]) != len(samples[k]) for k in hot):
                    raise RuntimeError('duplicate images: '+key)
                print(key, {k: metrics(v) for k,v in samples.items()}, flush=True)
            for lang, worker in workers.items():
                worker.stdin.close()
                _, status, usage = os.wait4(worker.pid, 0)
                worker.returncode = os.waitstatus_to_exitcode(status)
                if worker.returncode:
                    raise RuntimeError((lang, worker.returncode))
                results['worker_peak_MiB'][lang] = usage.ru_maxrss / (1048576 if sys.platform == 'darwin' else 1024)
    print('worker peak MiB', results['worker_peak_MiB'])
    results['summary'] = {key: {k:metrics(v) for k,v in pair.items()} for key,pair in results['data'].items()}
    (out/'results.json').write_text(json.dumps(results, indent=2, default=str, ensure_ascii=False)+'\n')


if __name__ == '__main__':
    main()
