#!/usr/bin/env python3
"""GZ32p (#2189): the differing texels of the B1 copies on lavapipe.

    masks.py <lines with @I>

Reads the `@I` lines of a run with VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1
(`lavapipe-b1-api-images.txt.gz` once unpacked), decodes each case's
Result, Reference and ErrorMask PNGs (RGBA8, the normalised values
dEQP logs), and prints the differing pixels, the first four of them with
their result and reference, and how many of the differing pixels and of
the others have a channel at 255 (the top of the normalisation).
"""
import gzip
import sys, re, base64, zlib, struct, collections
def png(data):
    assert data[:8]==b'\x89PNG\r\n\x1a\n'; i=8; idat=b''
    while i<len(data):
        n,t=struct.unpack('>I4s',data[i:i+8]); c=data[i+8:i+8+n]; i+=12+n
        if t==b'IHDR': w,h,bd,ct=struct.unpack('>IIBB',c[:10])
        elif t==b'IDAT': idat+=c
    bpp={6:4,2:3}[ct]; raw=zlib.decompress(idat); s=w*bpp; out=[]; prev=bytearray(s); p=0
    for y in range(h):
        f=raw[p]; line=bytearray(raw[p+1:p+1+s]); p+=1+s
        for x in range(s):
            a=line[x-bpp] if x>=bpp else 0; b=prev[x]; cc=prev[x-bpp] if x>=bpp else 0
            if f==1: line[x]=(line[x]+a)&255
            elif f==2: line[x]=(line[x]+b)&255
            elif f==3: line[x]=(line[x]+(a+b)//2)&255
            elif f==4:
                pa,pb,pc=abs(b-cc),abs(a-cc),abs(a+b-2*cc)
                pr=a if pa<=pb and pa<=pc else (b if pb<=pc else cc); line[x]=(line[x]+pr)&255
        out.append([tuple(line[x*bpp:x*bpp+bpp]) for x in range(w)]); prev=line
    return w,h,out
imgs=collections.defaultdict(dict); cur=None
for l in (gzip.open if sys.argv[1].endswith(".gz") else open)(sys.argv[1], "rt"):
    if not l.startswith('@I '): continue
    _,name,rest=(l.rstrip('\n')+' ').split(' ',2); rest=rest.strip()
    m=re.match(r'<Image Name="([^"]+)"',rest)
    if m: cur=[m.group(1),'']; imgs[name][cur[0]]=cur; continue
    if rest.startswith('</Image') or rest.startswith('<'): continue
    if cur and rest: cur[1]+=rest
for name,d in imgs.items():
    print(name.split('.')[-3:], sorted(d))
    dec={k:png(base64.b64decode(v[1])) for k,v in d.items()}
    if 'ErrorMask' in dec:
        w,h,em=dec['ErrorMask']; bad=[(x,y) for y in range(h) for x in range(w) if em[y][x][:3]!=(0,255,0)]
        print('  differing pixels', len(bad), 'of', w*h, bad[:6])
        R=dec.get('Result'); F=dec.get('Reference')
        for (x,y) in bad[:4]:
            print('   ', (x,y), 'result', R[2][y][x] if R else None, 'reference', F[2][y][x] if F else None)
print('--- 255 share')
for name,d in imgs.items():
    dec={k:png(base64.b64decode(v[1])) for k,v in d.items()}
    w,h,em=dec['ErrorMask']; R=dec['Result'][2]
    bad=[(x,y) for y in range(h) for x in range(w) if em[y][x][:3]!=(0,255,0)]
    good=[(x,y) for y in range(h) for x in range(w) if em[y][x][:3]==(0,255,0)]
    f=lambda ps: sum(1 for (x,y) in ps if 255 in R[y][x][:3])
    print(name.split('.')[-3], 'differing with a 255:', f(bad), '/', len(bad), ' others with a 255:', f(good), '/', len(good))
