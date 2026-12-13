#!/usr/bin/env python3
# GZ33a (#2204): snan.py <lines .txt>: by case, the texels with a signalling NaN channel (exponent all ones, top mantissa bit clear, mantissa not zero) in the copy's source (as R11G11B10 bits) and in the destination as the copy finds it.
import json, sys, collections
def snan(w):
    out = []
    for c, (sh, bits) in enumerate([(0, 11), (11, 11), (22, 10)]):
        v = (w >> sh) & ((1 << bits) - 1); mb = bits - 5
        e, m = v >> mb, v & ((1 << mb) - 1)
        if e == 31 and m and not m >> (mb - 1):
            out.append(f'{"RGB"[c]} {v:03x}')
    return out
cases = collections.OrderedDict()
for line in open(sys.argv[1], errors='replace'):
    if line.startswith('@H ') and 'gz33a' in line:
        _, case, js = line.split(' ', 2)
        cases.setdefault(case, []).append(json.loads(js)['message'].split('gz33a: ', 1)[1])
for case, ms in cases.items():
    groups = collections.OrderedDict()
    n = 0
    for m in ms:
        if ' part ' in m:
            name = m.split(': ', 2)[1].split(' part ')[0]
            groups.setdefault((n, name), []).extend(m.split(': ', 2)[2].split())
        else:
            n += 1
    print('==', case.split('2d_to_2d.')[-1])
    for (n, name), words in groups.items():
        hits = [(k, w) for k, w in enumerate(words) if snan(int(w, 16))]
        print(f'   #{n} {name}: {len(words)} texels, {len(hits)} with a signalling NaN', ' '.join(f'{k}:{w}' for k, w in hits[:8]))
