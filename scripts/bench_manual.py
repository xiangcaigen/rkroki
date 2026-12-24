#!/usr/bin/env python3
"""本机 rkroki 性能对比。只用 Python 标准库和已有二进制，不编译、不重启常驻服务。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
from datetime import datetime
import hashlib
from http.client import HTTPConnection
import json
import math
import os
from pathlib import Path
import platform
import re
import signal
from statistics import median
import subprocess as sp
import sys
from threading import Barrier
from time import perf_counter_ns
import traceback
import zipfile

import bench_java as core  # 仅使用现有 Rust worker 协议、模板和输出校验，不调用 Java

ROOT = Path(__file__).resolve().parents[1]
OLD = ROOT / '.tools/pre045/target/release/rkroki'
NEW = ROOT / 'target/release/rkroki'
JOBS = 4
MAGIC = {'svg': b'<svg', 'png': b'\x89PNG\r\n\x1a\n', 'pdf': b'%PDF-'}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def stats(ns, wall_ns=None):
    ordered = sorted(ns)
    return dict(n=len(ns), p50=median(ns) / 1e6,
                p95=ordered[math.ceil(.95 * len(ns)) - 1] / 1e6,
                p99=ordered[math.ceil(.99 * len(ns)) - 1] / 1e6,
                rate=len(ns) * 1e9 / (wall_ns or sum(ns)), samples_ns=ns)


def http_phases(batches):
    """Keep each connection's first request separate without trimming slow samples."""
    first = [batch[0] for batch in batches if batch]
    rest = [ns for batch in batches for ns in batch[1:]]
    # Per-phase throughput cannot be inferred from overlapping client durations.
    later = stats(rest) if rest else {}
    return {'first_ms': [ns / 1e6 for ns in first],
            'later': {k: later[k] for k in ('n', 'p50', 'p95', 'p99') if k in later}}


@contextmanager
def deadline():
    def expired(*_):
        raise TimeoutError('等待子进程超过 30 秒')
    previous = signal.signal(signal.SIGALRM, expired)
    signal.alarm(30)
    try:
        yield
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)


@contextmanager
def process(binary, *args):
    # Each server has its own process group, including its child renderers.
    server = args[0] == 'serve'
    child = sp.Popen([binary, *args], start_new_session=True,
                     stdin=sp.DEVNULL if server else sp.PIPE,
                     stdout=sp.DEVNULL if server else sp.PIPE,
                     stderr=sp.PIPE if server else None)
    try:
        yield child
    finally:
        if child.poll() is None:
            try:
                os.killpg(child.pid, signal.SIGTERM)
                child.wait(timeout=3)
            except ProcessLookupError:
                child.wait()
            except sp.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
        for pipe in (child.stdin, child.stdout, child.stderr):
            if pipe:
                pipe.close()


def cases(quick):
    for name, template, fmt in core.CASES:
        yield name + '-' + fmt, template, fmt, 5 if quick else 300
    long = '@startuml\ntitle Batch #ID\n' + ''.join(
        f'P{i%8} -> P{(i+1)%8}: message {i:02d}\n' for i in range(1024)) + '@enduml\n'
    cloud = (ROOT / 'examples/cloud.puml').read_text().replace(': sync', ': sync #ID')
    ports = (ROOT / 'examples/ports.puml').read_text().replace('@startuml', '@startuml\ntitle Ports #ID')
    for name, template in [('sequence-1024', long), ('cloud', cloud), ('ports', ports)]:
        yield name + '-svg', template, 'svg', 3 if quick else 60


def variation_cases(quick):
    # Controls for the shared-prelude and stable-frame cases. Keep them out
    # of the historical workload and run them only after all baseline cases.
    cloud = (ROOT / 'examples/cloud.puml').read_text().replace(': sync', ': sync #ID')
    alternate = cloud.replace('EC2', 'Lambda')
    yield 'cloud-alternate-svg', (cloud, alternate), 'svg', 4 if quick else 60
    title = core.SEQ.replace('title 订单查询', 'title 订单查询 #ID')
    yield 'sequence-title-png', title, 'png', 4 if quick else 60


def verify(name, fmt, image, number):
    case = name.rsplit('-', 1)[0]
    if case == 'sequence-title':
        core.check(image, fmt, number, 'sequence')
    elif case in ('sequence', 'activity', 'long'):
        core.check(image, fmt, number, case)
    elif (not image.startswith(MAGIC[fmt]) or not image.rstrip().endswith(b'</svg>')
          or str(number).encode() not in image or b'Syntax Error' in image):
        raise ValueError(f'{name}: SVG 内容或编号异常')
    if case == 'cloud-alternate' and image.count(b'<image ') != 2:
        raise ValueError(f'{name}: 缺少云图标')


def paired(data, binaries, workers, name, template, fmt, count, warmup):
    print(f'  {name}，每版 {count} 次，预热 {warmup} 次', flush=True)
    times = {key: [] for key in binaries}
    identical = 0
    for i in range(warmup + count):
        number = 1000000 + i
        variant = template[i % len(template)] if isinstance(template, tuple) else template
        source = variant.replace('ID', str(number))
        images = []
        # Keep icon order alternating, but balance which binary sees each
        # icon first over a four-edit cycle. Preserve historical cases.
        order = i // 2 if isinstance(template, tuple) else i
        for key in list(binaries)[::1 if order % 2 == 0 else -1]:
            if workers is None:
                cmd = [binaries[key], 'render', '-f', fmt]
                payload = source.encode()
                start = perf_counter_ns()
                img = sp.check_output(cmd, input=payload, timeout=30)
                ns = perf_counter_ns() - start
            else:
                with deadline():
                    ns, img = core.request(workers[key], 'rust', fmt, source)
            verify(name, fmt, img, number)
            if i >= warmup:
                times[key].append(ns)
                images.append(img)
        if len(images) == 2 and images[0] == images[1]:
            identical += 1
    row = {key: stats(samples) for key, samples in times.items()}
    if len(binaries) == 2:
        row['identical'] = identical
    row['warmup'] = warmup
    data['cases'][('CLI ' if workers is None else 'worker ') + name] = row


def http_request(conn, fmt, number, expected):
    body = core.SEQ.replace('ID', str(number)).encode()
    start = perf_counter_ns()
    conn.request('POST', '/plantuml/' + fmt, body, {'Content-Type': 'text/plain'})
    response = conn.getresponse()
    image = response.read()
    ns = perf_counter_ns() - start
    cache = response.getheader('X-Cache')
    if response.status != 200 or cache != expected or not image.startswith(MAGIC[fmt]):
        raise ValueError(f'{fmt}: HTTP {response.status}, X-Cache={cache}，预期 {expected}，{image[:60]!r}')
    if fmt == 'svg' and str(number).encode() not in image:
        raise ValueError('HTTP SVG 返回的订单编号错误')
    return ns


def read_metrics(connect):
    conn = connect()
    try:
        conn.request('GET', '/metrics')
        response = conn.getresponse()
        if response.status != 200:
            raise ValueError(f'/metrics: HTTP {response.status}')
        return json.loads(response.read())
    finally:
        conn.close()


def stage_delta(before, after, fmt, count, cache):
    # The two snapshots bracket just one timed batch, not its seed requests.
    if after['requests'] - before['requests'] != count:
        raise ValueError('批次请求数与服务指标不符')
    executions = after['renders'] - before['renders']
    if executions != (count if cache == 'MISS' else 0):
        raise ValueError('实际渲染数与批次缓存状态不符')
    if 'by_format' in before:
        a, b = (s['by_format'][fmt] for s in (before, after))
        diff = {k: b[k] - a[k] for k in ('completed', 'executions', 'request_ns', 'queue_ns', 'worker_ns')}
        if diff['completed'] != count or diff['executions'] != executions or min(diff.values()) < 0:
            raise ValueError('分格式指标不完整')
        return diff
    # 0.4.3 has cumulative microseconds only. No unrelated traffic reaches
    # these private per-suite servers; do not invent a queue time.
    return dict(completed=count, executions=executions, queue_ns=None,
                request_ns=(after['request_us'] - before['request_us']) * 1000,
                worker_ns=(after['render_us'] - before['render_us']) * 1000)


def http_suite(data, key, binary, quick, first_wave=None):
    started = perf_counter_ns()
    with process(binary, 'serve', '--listen', '127.0.0.1:0', '--jobs', str(JOBS), '--warmup') as server:
        with deadline():
            line = server.stderr.readline().decode(errors='replace').strip()
        ready_ms = (perf_counter_ns() - started) / 1e6
        match = re.match(r'rkroki http://127\.0\.0\.1:(\d+)\s', line)
        if not match:
            raise RuntimeError('临时服务启动失败：' + line)
        port = int(match[1])
        print(f'  {key} HTTP 127.0.0.1:{port}，并发 {JOBS}', flush=True)

        def connect():
            return HTTPConnection('127.0.0.1', port, timeout=20)

        # Probe only metrics, never a render, before recording the warm pool.
        metrics = read_metrics(connect)
        startup = dict(ready_ms=ready_ms, workers=metrics.get('workers', {}))

        if first_wave:
            # A separate server, no serial seeding. Synchronize clients before
            # connecting; connection setup remains part of the measured request.
            if metrics['requests'] or metrics['renders']:
                raise ValueError('首批请求前已有业务流量')
            gate = Barrier(JOBS, timeout=20)

            def first_request(index):
                conn = connect()
                try:
                    gate.wait()
                    return http_request(conn, first_wave, 5000000 + index, 'MISS')
                finally:
                    conn.close()

            with ThreadPoolExecutor(JOBS) as pool:
                startup['samples_ns'] = list(pool.map(first_request, range(JOBS)))
            data.setdefault('first_wave', {}).setdefault(first_wave, {})[key] = startup
            return

        data.setdefault('startup', {})[key] = startup
        with ThreadPoolExecutor(JOBS) as pool:
            for fmt in MAGIC:
                for cache, count in [('MISS', 200), ('HIT', 1000)]:
                    n = 12 if quick else count

                    def batch(index):
                        conn = connect()
                        try:
                            return [http_request(conn, fmt, 2000000 + i if cache == 'MISS'
                                                 else 1000000, cache)
                                    for i in range(index, n, JOBS)]
                        finally:
                            conn.close()

                    # Seed the HIT entry after the MISS phase to avoid eviction.
                    seed = connect()
                    try:
                        if cache == 'MISS':
                            for i in range(JOBS):
                                http_request(seed, fmt, 3000000 + i, 'MISS')
                        else:
                            http_request(seed, fmt, 1000000, 'MISS')
                            http_request(seed, fmt, 1000000, 'HIT')
                    finally:
                        seed.close()
                    before = read_metrics(connect)
                    start = perf_counter_ns()
                    batches = list(pool.map(batch, range(JOBS)))
                    samples = [t for batch_times in batches for t in batch_times]
                    elapsed = perf_counter_ns() - start
                    after = read_metrics(connect)
                    result = stats(samples, elapsed)
                    result['server'] = stage_delta(before, after, fmt, n, cache)
                    result['phases'] = http_phases(batches)
                    data['cases'].setdefault(f'HTTP {fmt} {cache}', {})[key] = result
        data['metrics'][key] = after


def http_rounds(data, binaries, quick):
    data['order'] = list(binaries)
    for key, binary in binaries.items():
        http_suite(data, key, binary, quick)
    if len(binaries) > 1:
        reverse = data['http_reverse'] = dict(order=list(reversed(binaries)), cases={}, metrics={})
        for key in reverse['order']:
            http_suite(reverse, key, binaries[key], quick)


def mixed_edits():
    cloud, title = variation_cases(False)
    ec2, alternate = cloud[1]
    return [('cloud-alternate-svg', ec2, 'svg'), ('sequence-title-png', title[1], 'png'),
            ('cloud-alternate-svg', alternate, 'svg'), ('sequence-png', core.SEQ, 'png'),
            ('cloud-png', alternate, 'png'), ('sequence-title-png', title[1], 'png'),
            ('cloud-png', ec2, 'png'), ('sequence-png', core.SEQ, 'png')]


def mixed_memory(data, key, binary, quick):
    step = 8 if quick else 200
    edits = mixed_edits()
    curve = data.setdefault('mixed_rss_mib', {})[key] = {}
    print(f'  {key} 混合编辑内存，{10 * step} 张', flush=True)
    with process(binary, 'worker') as worker:
        for i in range(10 * step):
            name, template, fmt = edits[i % len(edits)]
            number = 6000000 + i
            with deadline():
                _, image = core.request(worker, 'rust', fmt, template.replace('ID', str(number)))
            if name == 'cloud-png':
                if not image.startswith(MAGIC['png']) or not image.endswith(b'IEND\xaeB\x60\x82'):
                    raise ValueError('混合编辑 PNG 不完整')
            else:
                verify(name, fmt, image, number)
            if (i + 1) % step == 0:
                rss = sp.check_output(['ps', '-o', 'rss=', '-p', str(worker.pid)], timeout=5)
                curve[i + 1] = round(int(rss) / 1024, 2)


def memory_test(data, key, binary, quick):
    # Dedicated process: RSS here does not include the HTTP cache or Python.
    step = 10 if quick else 1000
    print(f'  {key} 单 worker 内存，{10 * step} 张', flush=True)
    curve = data['rss_mib'][key] = {}
    with process(binary, 'worker') as worker:
        for i in range(10 * step):
            name, template, fmt = core.CASES[i % 3]
            number = 4000000 + i
            with deadline():
                _, image = core.request(worker, 'rust', fmt, template.replace('ID', str(number)))
            core.check(image, fmt, number, name)
            if (i + 1) % step == 0:
                rss = sp.check_output(['ps', '-o', 'rss=', '-p', str(worker.pid)], timeout=5)
                curve[i + 1] = round(int(rss) / 1024, 2)


def http_diagnostics(data):
    rows = []
    for run in [data, data.get('http_reverse', {})]:
        order = ' → '.join(run.get('order', []))
        for name, cases_by_key in run.get('cases', {}).items():
            for key in run.get('order', []):
                case = cases_by_key.get(key, {})
                if 'server' not in case:
                    continue
                counters = case['server']
                def mean(field, count):
                    value = counters[field]
                    return f'{value / count / 1000:.2f}' if count and value is not None else '—'
                n = counters['executions']
                later = case['phases']['later']
                rows.append(f"|{order}|{name}|{key}|{case['p50']:.3f}|{case['p99']:.3f}|"
                            f"{later['p99']:.3f}|{case['rate']:.1f}|"
                            f"{mean('request_ns', counters['completed'])}|{mean('queue_ns', n)}|"
                            f"{mean('worker_ns', n)}|")
    if not rows:
        return []
    return ['', '## HTTP 顺序对照与服务端分段', '',
            '上方常规结果只含首轮。反向轮使用新服务，独立统计。指标读取在计时区间外。'
            '服务端请求为每次处理均值，排队与 worker 按实际执行次数平均；worker 含进程通信。'
            '旧版使用微秒累计差值，不提供排队时间。— 表示不适用或未提供。', '',
            '|顺序|场景|版本|P50 ms|P99 ms|后续 P99 ms|次/秒|服务端请求 μs|等许可 μs|worker μs|',
            '|---|---|---|---:|---:|---:|---:|---:|---:|---:|', *rows]


def markdown(data):
    lines = ['# rkroki 手动性能测试', '', f"状态：{data['status']} · {data['time']}",
             data['system'], '选项：' + json.dumps(data['options']), '']
    for key, meta in data['versions'].items():
        lines.append(f"- {key}: {meta['version']} · SHA256 {meta['sha256']}")
    lines += ['', '单位：延迟 ms，吞吐量 次/秒。P50 变化为 new 相对 old，负值表示更快。',
              'CLI 每次新进程；worker 不经过 HTTP 缓存；HTTP 为 4 并发，含连接和客户端开销。',
              'CLI/worker 吞吐量按计时区间合计推算，HTTP 按整批墙钟时间计算。', '',
              '|场景|版本|次数|P50|P95|P99|吞吐量|P50 变化|新旧字节相同|',
              '|---|---|---:|---:|---:|---:|---:|---:|---:|']
    for name, row in data['cases'].items():
        for key in ('old', 'new'):
            if key not in row:
                continue
            v = row[key]
            change = same = '—'
            if key == 'new' and 'old' in row:
                change = f"{v['p50'] / row['old']['p50'] - 1:+.1%}"
                if 'identical' in row:
                    same = f"{row['identical']}/{v['n']}"
            lines.append(f"|{name}|{key}|{v['n']}|{v['p50']:.3f}|{v['p95']:.3f}|"
                         f"{v['p99']:.3f}|{v['rate']:.1f}|{change}|{same}|")
    lines += ['', '字节差异也可能来自布局修复，并非自动判错。快速模式仅供检查流程。']
    phase_rows = []
    for name, row in data['cases'].items():
        for key in ('old', 'new'):
            phases = row.get(key, {}).get('phases')
            if not phases or not phases['later']:
                continue
            first = ' / '.join(f'{ms:.3f}' for ms in phases['first_ms'])
            later = phases['later']
            phase_rows.append(f"|{name}|{key}|{first}|{later['n']}|{later['p50']:.3f}|"
                              f"{later['p95']:.3f}|{later['p99']:.3f}|")
    if phase_rows:
        lines += ['', '## HTTP 首请求与后续请求（ms）', '',
                  '上表保留全部样本。下表按客户端连接分别取首个请求，按连接编号排列，并非时间顺序。'
                  '首个请求可能含建连和按需启动 worker 的开销，不等同于纯冷启动。', '',
                  '|场景|版本|各连接首请求|后续次数|后续 P50|后续 P95|后续 P99|',
                  '|---|---|---|---:|---:|---:|---:|', *phase_rows]
    if 'worker cloud-alternate-svg' in data['cases']:
        lines += ['', '附加对照：cloud-alternate-svg 交替导入 EC2 和 Lambda；'
                  'sequence-title-png 同时改变标题和消息编号。两项独立统计，不并入原场景。']
    lines += http_diagnostics(data)
    if data.get('first_wave'):
        lines += ['', '## 新服务的首批并发请求（ms）', '',
                  '每个格式和版本单独启动服务；只读取指标，不串行预先渲染。四个客户端同步开始，'
                  '均含建连、均为 MISS。仅列原始样本，不计入上表，不能当成 P99。', '',
                  '|格式|版本|启动到就绪|空闲 worker|四个请求|',
                  '|---|---|---:|---:|---|']
        for fmt, runs in data['first_wave'].items():
            for key, run in runs.items():
                samples = ' / '.join(f'{ns / 1e6:.3f}' for ns in run['samples_ns'])
                lines.append(f"|{fmt}|{key}|{run['ready_ms']:.2f}|{run['workers']['idle']}|{samples}|")
    for key, startup in data.get('startup', {}).items():
        lines += ['', f"### {key} 服务启动至就绪（含预热，单次）：{startup['ready_ms']:.2f} ms",
                  '', '首次渲染请求前的 worker 状态：' + json.dumps(startup['workers'])]
    for key, metrics in data['metrics'].items():
        lines += ['', f'### {key} HTTP 结束时的服务指标', '', json.dumps(metrics, ensure_ascii=False)]
    for key, curve in data['rss_mib'].items():
        lines += ['', f'### {key} 独立 worker RSS（已渲染张数 → MiB，采样值非峰值）', '',
                  json.dumps(curve)]
    for key, curve in data.get('mixed_rss_mib', {}).items():
        lines += ['', f'### {key} 独立 worker 混合编辑 RSS（云图 SVG/PNG、时序 PNG，MiB，非峰值）',
                  '', json.dumps(curve)]
    if data.get('error'):
        lines += ['', '### 未完成原因', '', data['error']]
    return '\n'.join(lines) + '\n'


def save_report(out, data):
    (out / 'REPORT.md').write_text(markdown(data), encoding='utf-8')
    (out / 'results.json').write_text(json.dumps(data, ensure_ascii=False, indent=2) + '\n',
                                      encoding='utf-8')
    archive = out / 'rkroki-report.zip'
    with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as z:
        for name in ('REPORT.md', 'results.json'):
            z.write(out / name, name)
    return archive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--quick', action='store_true', help='少量样本检查流程，不宜作为正式结果')
    parser.add_argument('--current-only', action='store_true', help='只测试当前 release')
    parser.add_argument('--no-http', action='store_true', help='跳过临时 HTTP 服务')
    parser.add_argument('--memory', action='store_true', help='独立 worker RSS：每版 10000 张 SVG，另开进程混合编辑 2000 张')
    args = parser.parse_args()
    now = datetime.now().astimezone()
    out = ROOT / 'verification/manual' / now.strftime('%Y%m%d-%H%M%S-%f')
    out.mkdir(parents=True, exist_ok=False)
    print('报告目录：', out, flush=True)
    data = dict(time=now.isoformat(), status='未完成', options=vars(args),
                system=f'{platform.system()} {platform.release()} {platform.machine()} · '
                       f'{os.cpu_count()} logical CPUs · Python {platform.python_version()}',
                versions={}, cases={}, metrics={}, rss_mib={}, script_sha256=sha(Path(__file__)))
    binaries = {'new': NEW} if args.current_only else {'old': OLD, 'new': NEW}
    stage = '检查二进制'
    try:
        for key, binary in binaries.items():
            if not binary.is_file():
                raise FileNotFoundError('缺少旧版，可使用 --current-only' if key == 'old'
                                        else '缺少 target/release/rkroki，请先构建 release')
            version = sp.check_output([binary, '--version'], text=True, timeout=10).strip()
            data['versions'][key] = dict(version=version, sha256=sha(binary))
            print(key, version, flush=True)
        stage = 'CLI 冷启动'
        paired(data, binaries, None, 'sequence-svg', core.SEQ, 'svg', 2 if args.quick else 9, 0)
        stage = '启动 worker'
        with ExitStack() as stack:
            workers = {k: stack.enter_context(process(b, 'worker')) for k, b in binaries.items()}
            for name, template, fmt, count in cases(args.quick):
                stage = 'worker ' + name
                paired(data, binaries, workers, name, template, fmt, count,
                       1 if args.quick else (100 if count == 300 else 10))
            for name, template, fmt, count in variation_cases(args.quick):
                stage = 'worker ' + name
                paired(data, binaries, workers, name, template, fmt, count, 2 if args.quick else 10)
        if not args.no_http:
            stage = 'HTTP 顺序对照'
            http_rounds(data, binaries, args.quick)
            for fmt in ('svg', 'png'):
                for key, binary in binaries.items():
                    stage = f'HTTP 首批 {fmt} {key}'
                    http_suite(data, key, binary, args.quick, first_wave=fmt)
        if args.memory:
            for key, binary in binaries.items():
                stage = 'RSS ' + key
                memory_test(data, key, binary, args.quick)
            for key, binary in binaries.items():
                stage = '混合编辑 RSS ' + key
                mixed_memory(data, key, binary, args.quick)
        stage = '校验二进制'
        for key, binary in binaries.items():
            if sha(binary) != data['versions'][key]['sha256']:
                raise RuntimeError(f'{key} 二进制在运行中发生变化，请重新测试')
        data['status'] = '快速检查完成' if args.quick else '完成'
    except (Exception, KeyboardInterrupt) as exc:
        data['error'] = f'{stage} · {type(exc).__name__}: {exc}'
        traceback.print_exc()
    finally:
        archive = save_report(out, data)
        print(data['status'], '，请发送：', archive, flush=True)
    return int('error' in data)


if __name__ == '__main__':
    sys.exit(main())
