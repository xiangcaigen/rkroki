"""Exercise the configured Markdown Preview Enhanced URLs and save the outputs."""
import sys, json, re, urllib.request, urllib.error
from pathlib import Path
from xml.etree import ElementTree as ET
settings=json.loads(Path('.vscode/settings.json').read_text())
base=settings['markdown-preview-enhanced.krokiServer']
assert base=='http://127.0.0.1:18080'
out=Path(sys.argv[1] if len(sys.argv)>1 else 'verification/v2/gallery')
out.mkdir(parents=True,exist_ok=True)
blocks=re.findall(r'```([^\n]+)\n(.*?)```',Path('examples/gallery.md').read_text(),re.S)
assert len(blocks)==5
for i,(kind,source) in enumerate(blocks):
    engine=kind.replace('kroki-','')
    for fmt in ['svg','png','pdf']:
        url=f'{base}/{engine}/{fmt}'
        if engine=='plantuml' and fmt=='svg': assert url==settings['markdown-preview-enhanced.plantumlServer']
        request=urllib.request.Request(url,source.strip().encode(),headers={'Content-Type':'text/plain; charset=utf-8'})
        with urllib.request.urlopen(request,timeout=15) as response:
            data=response.read()
            assert data.startswith({'svg':b'<svg','png':b'\x89PNG','pdf':b'%PDF-'}[fmt])
            if fmt=='svg':
                root=ET.fromstring(data)
                assert ['订单','Web','Client','Layout','lookup'][i] in ''.join(root.itertext())
            (out/f'{i+1}-{engine}.{fmt}').write_bytes(data)
            print(i+1,engine,fmt,response.status,len(data))
try:
    urllib.request.urlopen(base+'/plantuml/svg',b'@startuml\nA -> B\ninvalid syntax @@@\n@enduml')
    raise AssertionError('expected HTTP 400')
except urllib.error.HTTPError as error:
    data=error.read()
    assert error.code==400 and '第 3 行' in data.decode()
    ET.fromstring(data)
    (out/'syntax-error.svg').write_bytes(data)
    print('syntax diagnostic',error.code, 'line 3')
