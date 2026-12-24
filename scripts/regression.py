"""Compare PlantUML 1.2026.9 Vega diagrams and their official SVG references."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import re, tempfile, csv, hashlib, math, os, statistics, subprocess, sys, zipfile
from pathlib import Path
import xml.etree.ElementTree as ET

from svg_geometry import walk_svg

archive = Path('.tools/fixtures.zip')
assert hashlib.sha256(archive.read_bytes()).hexdigest()=='050e4147de6936a4c49bc15376db5d19ee658979f170d7b7f8337085ab66f870'
engine = os.environ.get('RKROKI','target/release/rkroki')
output = Path(sys.argv[1] if len(sys.argv)>1 else 'verification/v2/vega.csv')

def analyze(data):
    return walk_svg(ET.fromstring(data))

def compare(case):
    name,src,reference=case
    row=[name, int(reference is not None),0,'','','']
    try:
        command=[engine,'render']
        if not os.getenv('BASELINE'):
            command += ['--include-root',str(root / Path(name).parent)]
            if os.getenv('REFERENCE'): command.append('--reference-layout')
        result=subprocess.run(command,input=src,capture_output=True,timeout=8)
        if result.returncode:
            row[-1]=result.stderr.decode(errors='replace').strip()[:180] or str(result.returncode)
            return row
        actual=analyze(result.stdout)
        row[2]=1
        if reference:
            if os.getenv('SVG_PAIRS'):
                path=Path(os.environ['SVG_PAIRS'])/name
                path.parent.mkdir(parents=True,exist_ok=True)
                path.with_suffix('.actual.svg').write_bytes(result.stdout)
                path.with_suffix('.gold.svg').write_bytes(reference)
            gold=analyze(reference)
            a,b=Counter(t for t,_,_ in actual),Counter(t for t,_,_ in gold)
            if a or b: row[3]=round(2*sum((a&b).values())/(len(actual)+len(gold)),5)
            centers={t:(x,y) for t,x,y in gold if b[t]==1}
            dist=[math.dist((x,y),centers[t]) for t,x,y in actual if a[t]==1 and t in centers]
            if dist: row[4]=round(statistics.median(dist),5)
    except (ET.ParseError, ValueError,KeyError,subprocess.TimeoutExpired,AssertionError) as err:
        row[-1]=str(err)[:180]
    return row

work=tempfile.TemporaryDirectory()
root=Path(work.name)
with zipfile.ZipFile(archive) as z:
    for item in z.namelist():
        if '/src/test/resources/vega/' in item and item.endswith(('.zip','.puml','.iuml')):
            dest=root/item.split('/vega/')[1]
            dest.parent.mkdir(parents=True,exist_ok=True)
            dest.write_bytes(z.read(item))
    files=set(z.namelist())
    cases=[(f.split('/vega/')[1],z.read(f),z.read(f[:-5]+'.svg') if f[:-5]+'.svg' in files else None) for f in sorted(files) if '/src/test/resources/vega/' in f and f.endswith('.puml')]
with ThreadPoolExecutor(4) as pool:
    rows=list(pool.map(compare,cases))
with output.open('w',newline='') as f:
    writer=csv.writer(f)
    writer.writerow(['case','reference','rendered','text_f1','median_normalized_position_error','error'])
    writer.writerows(rows)
scores=[r[3] for r in rows if r[3]!='']
pos=[r[4] for r in rows if r[4]!='']
print(engine,'total',len(rows),'rendered',sum(r[2] for r in rows),'references',sum(r[1] for r in rows),'rendered with reference',sum(r[1]*r[2] for r in rows))
print('exact text',scores.count(1),'of',len(scores),'F1>=.95',sum(v>=.95 for v in scores),'median position error',statistics.median(pos),'of',len(pos),'within 5%',sum(v<=.05 for v in pos))
