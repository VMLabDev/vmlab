#!/usr/bin/env python3
# GZ33a (#2204): lost.py <lines .txt>: by case, each texel of the destination that held a signalling NaN after one launch of the copy and holds another word at a later launch or in the result, with both words.
import json, sys, collections
cases = collections.OrderedDict()
for line in open(sys.argv[1], errors='replace'):
    if line.startswith('@H ') and 'gz33a' in line:
        _, case, js = line.split(' ', 2)
        cases.setdefault(case, []).append(json.loads(js)['message'].split('gz33a: ', 1)[1])
def snan(w):
    for sh, bits in [(0, 11), (11, 11), (22, 10)]:
        v = (w >> sh) & ((1 << bits) - 1); mb = bits - 5
        e, m = v >> mb, v & ((1 << mb) - 1)
        if e == 31 and m and not m >> (mb - 1):
            return True
    return False
grand = 0
for case, ms in cases.items():
    groups = collections.OrderedDict(); n = 0
    for m in ms:
        if ' part ' in m:
            name = m.split(': ', 2)[1].split(' part ')[0]
            groups.setdefault((n, name), []).extend(m.split(': ', 2)[2].split())
        else:
            n += 1
    dst = [(k, w) for (k, name), w in groups.items() if name.startswith('slot 2') or name.startswith('after')]
    dst = dst[1:]  # from the first copy launch's view on
    lost = {}
    for i, (k, words) in enumerate(dst):
        for j in range(i + 1, len(dst)):
            later = dst[j][1]
            for t, w in enumerate(words):
                if snan(int(w, 16)) and later[t] != w and t not in lost:
                    lost[t] = (w, later[t], k, dst[j][0])
    grand += len(lost)
    print(f"{case.split('2d_to_2d.')[-1]}: {len(lost)} texels lost a signalling NaN")
    for t, (a, b, k, l) in sorted(lost.items())[:6]:
        print(f'   texel {t}: {a} at #{k} -> {b} at #{l} (xor {int(a,16) ^ int(b,16):08x})')
print('all cases:', grand)
