#!/usr/bin/env python3
# GZ33u (#2259): e5.py <lines .txt>: by case, the e5b9g9r9 words of dump.patch: each texel of the last destination as the next job finds it, against the source word (the sampled b10g11r11 image of the copy, or the destination's first state), and the canonical word of the source (the model's encode of its decode, model::rgb9e5 of model::rgb9e5_back).
import json, sys, math, collections

def back(w):
    s = 2.0 ** ((w >> 27) - 24)
    return [((w >> k) & 0x1ff) * s for k in (0, 9, 18)]

def enc(c):
    c = [min(max(f, 0.0), 65408.0) for f in c]
    m = max(c)
    e = math.frexp(m)[1] - 1 if m > 0 else -127
    e = max(e, -16)
    es = e + 16
    if math.floor(m * 2.0 ** (24 - es) + 0.5) == 512:
        es += 1
    s = 2.0 ** (24 - es)
    r, g, b = [int(math.floor(x * s + 0.5)) for x in c]
    return r | g << 9 | b << 18 | es << 27

def canon(w):
    return enc(back(w))

cases = collections.OrderedDict()
for line in open(sys.argv[1], errors='replace'):
    if line.startswith('@H ') and 'gz33u' in line:
        _, case, js = line.split(' ', 2)
        cases.setdefault(case, []).append(json.loads(js)['message'].split('gz33u: ', 1)[1])
for case, ms in cases.items():
    groups = []
    for m in ms:
        if ' part ' in m:
            name = m.split(': ', 2)[1].split(' part ')[0]
            if not groups or groups[-1][0] != name or int(m.split(' part ')[1].split(':')[0]) == 0:
                groups.append((name, []))
            groups[-1][1].extend(int(w, 16) for w in m.split(': ', 2)[2].split())
    after = [w for n, w in groups if n.startswith('after')]
    src = [w for n, w in groups if n.startswith('sampled')]
    if not after:
        continue
    first, last = after[0], after[-1]
    print(case.split('dEQP-VK.')[-1])
    print(f'  groups {len(groups)}: {len(after)} after a job, {len(src)} sampled')
    s = src[0] if src else first
    # A copy's regions move texels, so a written texel is matched to the
    # source by its word: one of the source's words, else the canonical
    # word of one of them.
    same = set(s)
    canonical = {}
    for w in s:
        canonical.setdefault(canon(w), w)
    kind = collections.Counter()
    shown = collections.Counter()
    for t, d in enumerate(last):
        if src and d == first[t]:
            k = 'not written (the first state)'
        elif (d == s[t]) if not src else (d in same):
            k = 'the same bits as a source word'
        elif d in canonical:
            w = canonical[d]
            k = 'the canonical word of a source word, other bits, the same values' if back(d) == back(w) else 'the canonical word of a source word, other values'
        else:
            k = 'other'
        kind[k] += 1
        if k.startswith('the canonical') and shown[k] < 4:
            shown[k] += 1
            w = canonical[d]
            print(f'    texel {t}: source {w:08x} result {d:08x} values {back(w)} -> {back(d)}')
        if k == 'other' and shown[k] < 4:
            shown[k] += 1
            print(f'    texel {t}: other result {d:08x} source here {s[t]:08x} canonical here {canon(s[t]):08x}')
    for k, n in kind.most_common():
        print(f'  {n:5d} {k}')
    nc = sum(1 for w in s if canon(w) != w)
    print(f'  {nc} of {len(s)} source words are not canonical')

# The words of each e5b9g9r9 texture a kernel samples (the image a copy
# back to a buffer reads): how many are not canonical, and the share of
# random words that are not.
for case, ms in cases.items():
    tex = collections.OrderedDict()
    for m in ms:
        if ' part ' in m and m.split(': ', 2)[1].startswith('sampled'):
            name = m.split(': ', 1)[0]
            tex.setdefault(name, []).extend(int(w, 16) for w in m.split(': ', 2)[2].split())
    for name, words in tex.items():
        nc = [w for w in words if canon(w) != w]
        print(f'{case.split("dEQP-VK.")[-1]}: {name}: sampled, {len(words)} words, {len(words) - nc.__len__()} canonical, {len(nc)} not')
import random
rng = random.Random(2259)
sample = [rng.getrandbits(32) for _ in range(100000)]
print(f'random words: {sum(1 for w in sample if canon(w) != w)} of {len(sample)} are not canonical')
