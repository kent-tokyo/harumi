#!/usr/bin/env python3
"""Generate the Adobe-GB1, Adobe-CNS1 and Adobe-Korea1 CID -> Unicode tables in
src/cjk_cid/ from Adobe's cmap-resources (BSD-3-Clause,
https://github.com/adobe-type-tools/cmap-resources).

usage: scripts/gen-cjk-tables.py <dir containing UniGB-UTF32-H, UniCNS-UTF32-H and UniKS-UTF32-H>

Each output (gb1_ucs.bin, cns1_ucs.bin, korea1_ucs.bin) holds one LEB128
varint per CID, from CID 0 up to the highest mapped CID:
  0      the CID is unmapped
  z + 1  z is the zigzag-encoded difference `cp - previous_cp - 1`, where
         previous_cp is the code point of the last mapped CID (0 at the start)
CID runs usually map to code point runs, so most entries are one byte.
"""
import pathlib, re, sys

src = pathlib.Path(sys.argv[1])
out = pathlib.Path(__file__).resolve().parent.parent / "src" / "cjk_cid"


def parse(path):
    text = path.read_text(encoding="latin1")
    mapping = {}
    for block in re.findall(r"begincidrange(.*?)endcidrange", text, re.S):
        for lo, hi, cid in re.findall(r"<([0-9a-fA-F]+)>\s*<([0-9a-fA-F]+)>\s*(\d+)", block):
            lo, hi, cid = int(lo, 16), int(hi, 16), int(cid)
            for i in range(hi - lo + 1):
                mapping.setdefault(lo + i, []).append(cid + i)
    for block in re.findall(r"begincidchar(.*?)endcidchar", text, re.S):
        for code, cid in re.findall(r"<([0-9a-fA-F]+)>\s*(\d+)", block):
            mapping.setdefault(int(code, 16), []).append(int(cid))
    return mapping


def discouraged(cp):
    # Prefer unified ideographs over radicals and compatibility forms.
    return 0x2E80 <= cp <= 0x2FDF or 0xF900 <= cp <= 0xFAFF or 0x2F800 <= cp <= 0x2FA1F


def varint(v, buf):
    while True:
        b = v & 0x7F
        v >>= 7
        if v:
            buf.append(b | 0x80)
        else:
            buf.append(b)
            return


for cmap, name in (("UniGB-UTF32-H", "gb1"), ("UniCNS-UTF32-H", "cns1"), ("UniKS-UTF32-H", "korea1")):
    cid_to_uni = {}
    for cp, cids in sorted(parse(src / cmap).items()):
        for cid in cids:
            if cid not in cid_to_uni or (discouraged(cid_to_uni[cid]) and not discouraged(cp)):
                cid_to_uni[cid] = cp
    buf = bytearray()
    prev = 0
    for cid in range(max(cid_to_uni) + 1):
        cp = cid_to_uni.get(cid)
        if cp is None:
            varint(0, buf)
            continue
        d = cp - prev - 1
        varint(((d << 1) ^ (d >> 63)) + 1, buf)
        prev = cp
    (out / f"{name}_ucs.bin").write_bytes(buf)
    print(f"{name}_ucs.bin: {max(cid_to_uni) + 1} CIDs, {len(cid_to_uni)} mapped, {len(buf)} bytes")
