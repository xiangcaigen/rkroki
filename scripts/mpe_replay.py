#!/usr/bin/env python3
"""Replay the requests Markdown Preview Enhanced 0.8.42 makes for a Markdown file.

The request shape is taken from the installed extension (out/web/extension.js):
plantuml/puml blocks are trimmed, wrapped in @startuml/@enduml when they have no
@start directive, and POSTed to `markdown-preview-enhanced.plantumlServer` as
text/plain; kroki-* blocks are POSTed to `<krokiServer>/<engine>/<output|svg>`.
A response whose content type contains "svg" is inlined as text by the preview.
This is an HTTP replay, not a measurement of editor refresh or browser painting.
"""
import argparse, json, re, time, urllib.error, urllib.request
from pathlib import Path
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
LABELS = ['订单', 'Web', 'Client', 'Layout', 'lookup']


def request(url, body):
    req = urllib.request.Request(url, body.encode(), {'Content-Type': 'text/plain; charset=utf-8'})
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=30) as response:
            return response.status, {k.lower(): v for k, v in response.headers.items()}, response.read(), time.perf_counter() - start
    except urllib.error.HTTPError as error:
        return error.code, {k.lower(): v for k, v in error.headers.items()}, error.read(), time.perf_counter() - start


def plantuml_body(content):
    content = content.strip()
    start = re.search(r'^@start(.+?)\s+', content, re.M)
    if start and not re.search(r'^@end' + re.escape(start.group(1)), content, re.M):
        return '@startuml\n@enduml'
    return content if start else f'@startuml\n{content}\n@enduml'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', help='override both server URLs, e.g. http://127.0.0.1:18080')
    parser.add_argument('--out', default=str(ROOT / 'verification/v3/mpe'))
    parser.add_argument('--markdown', default=str(ROOT / 'examples/gallery.md'))
    args = parser.parse_args()
    settings = json.loads((ROOT / '.vscode/settings.json').read_text())
    plantuml_url = args.base + '/plantuml/svg' if args.base else settings['markdown-preview-enhanced.plantumlServer']
    kroki_url = (args.base or settings['markdown-preview-enhanced.krokiServer']).rstrip('/')
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    blocks = re.findall(r'```([^\n]+)\n(.*?)```', Path(args.markdown).read_text(), re.S)
    rows = []
    for index, (language, content) in enumerate(blocks):
        if re.match(r'^(puml|plantuml)', language):
            url, body = plantuml_url, plantuml_body(content)
        elif language.startswith('kroki-'):
            url, body = f"{kroki_url}/{language.removeprefix('kroki-')}/svg", content.strip()
        else:
            rows.append({'block': language, 'skipped': 'not sent to a local server'})
            continue
        status, headers, data, elapsed = request(url, body)
        row = {'block': language, 'url': url, 'status': status, 'ms': round(elapsed * 1000, 3),
               'content_type': headers.get('content-type'), 'x_cache': headers.get('x-cache'),
               'etag': headers.get('etag'), 'bytes': len(data)}
        assert status == 200, row
        assert headers.get('content-type', '').startswith('image/svg+xml'), row
        root = ET.fromstring(data)
        assert root.tag.endswith('}svg')
        text = ''.join(root.itertext())
        assert LABELS[index] in text, (index, language, text[:200])
        assert 'Syntax Error' not in text
        row['label'] = LABELS[index]
        (out / f'{index + 1}-{language}.svg').write_bytes(data)
        rows.append(row)
        print(index + 1, language, status, row['ms'], 'ms', row['x_cache'], row['bytes'], 'bytes')

    # A block without @startuml is wrapped by the extension before it is sent.
    status, headers, data, elapsed = request(plantuml_url, plantuml_body('A -> B: wrapped'))
    assert status == 200 and b'wrapped' in data
    rows.append({'block': 'implicit @startuml', 'url': plantuml_url, 'status': status,
                 'ms': round(elapsed * 1000, 3), 'x_cache': headers.get('x-cache'), 'bytes': len(data)})
    print('implicit @startuml', status, round(elapsed * 1000, 3), 'ms')

    # A syntax error must come back as a diagnostic image, not as a broken preview.
    status, headers, data, elapsed = request(plantuml_url, plantuml_body('@startuml\nA -> B\nbad @@@\n@enduml'))
    assert status == 400 and headers.get('content-type', '').startswith('image/svg+xml')
    card = data.decode()
    assert '第 3 行' in card and '约第 1 列' in card, card[:300]
    ET.fromstring(data)
    (out / 'syntax-error.svg').write_bytes(data)
    rows.append({'block': 'syntax error', 'url': plantuml_url, 'status': status,
                 'ms': round(elapsed * 1000, 3), 'bytes': len(data), 'line': 3})
    print('syntax error', status, round(elapsed * 1000, 3), 'ms, line 3')
    (out / 'replay.json').write_text(json.dumps(rows, indent=2, ensure_ascii=False) + '\n')
    print('wrote', out / 'replay.json')


if __name__ == '__main__':
    main()
