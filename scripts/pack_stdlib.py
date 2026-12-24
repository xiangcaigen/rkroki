"""Build an offline archive from the pinned plantuml-stdlib source zip.

The generated assets/stdlib.zip is gitignored and intended only for local
development/testing. Do not commit it or distribute a binary embedding it:
upstream cloud icon libraries carry their own licenses (e.g. CC-BY-ND-2.0),
and this script rewrites 16z sprites and paths.
"""
import base64, re, zipfile, zlib, sys
from pathlib import Path

SOURCE = '6a9993f714ef61f4cd565726531d142151f86389'
ALPHABET = bytes.maketrans(b'0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-_',
                           b'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/')

def sprite(match):
    name,w,h,encoded = match.groups()
    width, height = int(w), int(h)
    encoded = b''.join(encoded.split()).translate(ALPHABET)
    payload = base64.b64decode(encoded + b'A' * (-len(encoded) % 4))
    pixels = zlib.decompressobj(-15).decompress(payload + bytes(8))
    assert len(pixels) == width*height and max(pixels)<16, name
    digits = pixels.translate(bytes.maketrans(bytes(range(16)), b'0123456789ABCDEF'))
    rows = b'\n'.join(digits[i:i+width] for i in range(0,len(digits),width))
    return b'sprite $%s [%sx%s/16] {\n%s\n}' % (name,w,h,rows)

with zipfile.ZipFile(sys.argv[1]) as src, zipfile.ZipFile('assets/stdlib.zip','w') as out:
    assert src.comment.decode() == SOURCE
    for file in sorted(src.namelist()):
        parts=file.split('/',2)
        if len(parts)<3 or parts[1]!='stdlib': continue
        name=parts[2].lower()
        if not name.startswith(('awslib20/', 'azure/', 'k8s/', 'gcp2026/')): continue
        if not name.endswith(('.puml','.md','.txt')): continue
        data=src.read(file)
        data=re.sub(rb'sprite\s+\$([\w.-]+)\s*\[(\d+)x(\d+)/16z\]\s*\{([^}]+)\}',sprite,data)
        out.writestr(zipfile.ZipInfo(name),data,compress_type=zipfile.ZIP_DEFLATED)
    print(len(out.namelist()), 'files')
