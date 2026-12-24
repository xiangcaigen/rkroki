"""Compare two Vega runs produced by regression.py with SVG_PAIRS set.

Strict checks use the previous binary as baseline, not arbitrary layout
equality with Java. Pixel distances also show each version vs Java.
"""
import argparse
from collections import Counter
import csv
import json
import math
from pathlib import Path
import re
import subprocess
import xml.etree.ElementTree as ET

from svg_geometry import walk_svg


def numbers(value):
    tokens = re.findall(r'[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?', value)
    return list(map(float, tokens))


def findings(path):
    root = ET.parse(path).getroot()
    x0, y0, w, h = map(float, root.get('viewBox').split())
    boxes, issues, edges = [], Counter(), Counter()
    ids = {e.get('id'): e.get('data-qualified-name', e.get('id'))
           for e in root.iter() if e.get('id')}

    def visit(el, matrix):
        a, b, c, d, tx, ty = matrix
        if el.tag.endswith('}text'):
            name = ' '.join(''.join(el.itertext()).split())
            if not name:
                return
            x, y = float(el.get('x', 0)), float(el.get('y', 0))
            size = float(el.get('font-size', 14))
            width = float(el.get('textLength', 0))
            # Without a declared length only check the anchor, not guessed glyphs.
            points = [(a*u+c*v+tx, b*u+d*v+ty)
                      for u in (x, x+width) for v in (y-size*.75, y+size*.15)]
            xs, ys = zip(*points)
            if min(xs)<x0-2 or min(ys)<y0-2 or max(xs)>x0+w+2 or max(ys)>y0+h+2:
                issues['outside:'+name] += 1
            if width and abs(b)+abs(c)<1e-6:
                boxes.append((min(xs), max(xs), min(ys), max(ys), name))
        if el.get('class') == 'link':
            endpoints = (el.get('data-entity-' + n, '?') for n in ('1', '2'))
            nodes = tuple(ids.get(endpoint, endpoint) for endpoint in endpoints)
            # Match each polygon tip to its nearer spline endpoint. This
            # distinguishes a reversed arrow from a translated link.
            paths = [n for n in el if n.tag.endswith('}path')]
            coords = numbers(paths[0].get('d', '')) if paths else []
            tips = []
            for arrow in el:
                if not arrow.tag.endswith('}polygon'):
                    continue
                tip = numbers(arrow.get('points', ''))[:2]
                if len(tip) == 2 and len(coords) >= 4:
                    start = math.dist(tip, coords[:2]) < math.dist(tip, coords[-2:])
                    tips.append('start' if start else 'end')
                else:
                    tips.append('other')
            edges[nodes, el.get('data-link-type'), len(paths), tuple(sorted(tips))] += 1

    walk_svg(root, visit)
    boxes.sort()
    for i, (x, r, y, bottom, name) in enumerate(boxes):
        for j in range(i+1, len(boxes)):
            u, right, v, end, other = boxes[j]
            if u >= r:
                break
            if (min(r,right)-u > .55*min(r-x,right-u)
                    and min(bottom,end)-max(y,v) > .5*min(bottom-y,end-v)):
                issues['overlap:'+' / '.join(sorted((name,other)))] += 1
    return issues, edges


def rows(path):
    with path.open() as f:
        result = list(csv.DictReader(f))
    by_case = {r['case']:r for r in result}
    if not result or len(by_case) != len(result):
        raise ValueError('empty run or duplicate cases')
    return by_case


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('before',type=Path)
    p.add_argument('after',type=Path)
    p.add_argument('old_pairs',type=Path)
    p.add_argument('new_pairs',type=Path)
    p.add_argument('output',type=Path)
    p.add_argument('--pixel-tool',default='target/release/examples/pixel_diff')
    p.add_argument('--max-pixel-increase',type=float,default=.02)
    args = p.parse_args()
    old, new = rows(args.before), rows(args.after)
    if old.keys()!=new.keys():
        raise SystemExit('corpus changed')
    failures, changes, checks = [], {}, []
    for name, prev in old.items():
        now = new[name]
        if any(now[k]!=prev[k] for k in ('reference','rendered','text_f1')) or (now['error'] and not prev['error']):
            failures.append([name,'render, reference or text changed'])
        key='median_normalized_position_error'
        if prev[key] and (not now[key] or float(now[key])>max(.05,float(prev[key])+.005)):
            failures.append([name,'position regression'])
        if prev['reference']!='1' or prev['rendered']!='1':
            continue
        file = Path(name).with_suffix('.actual.svg')
        a,b=args.old_pairs/file,args.new_pairs/file
        reference = Path(name).with_suffix('.gold.svg')
        gold = args.new_pairs / reference
        if gold.read_bytes() != (args.old_pairs / reference).read_bytes():
            raise SystemExit(f'reference changed: {name}')
        before,links=findings(a)
        after,links2=findings(b)
        if after-before:
            failures.append([name,dict(after-before)])
        if links!=links2:
            failures.append([name,'link endpoints, paths or arrowheads changed'])
        if before or after or a.read_bytes()!=b.read_bytes():
            changes[name]={'before':dict(before),'after':dict(after)}
        checks.append((name,[str(a),str(b),str(gold)]))
    if not checks:
        raise SystemExit('no reference pairs')
    data=''.join(json.dumps(paths)+'\n' for _,paths in checks)
    result=subprocess.run([args.pixel_tool],input=data,text=True,stdout=subprocess.PIPE,check=True)
    scores=result.stdout.splitlines()
    if len(scores)!=len(checks):
        raise SystemExit('incomplete pixel run')
    changed=0
    for (name,_),line in zip(checks,scores):
        delta,old_error,new_error=json.loads(line)
        if delta:
            changed+=1
            changes.setdefault(name,{}).update(changed_pixels=delta,old_vs_gold=old_error,new_vs_gold=new_error)
            if new_error-old_error>args.max_pixel_increase:
                failures.append([name,'pixel distance increased',new_error-old_error])
    summary={'cases':len(old),'compared':len(checks),'pixel_changes':changed,'failures':failures}
    args.output.write_text(json.dumps({**summary,'details':changes},indent=2,ensure_ascii=False)+'\n')
    print(summary)
    if failures:
        raise SystemExit(1)


if __name__=='__main__':
    main()
