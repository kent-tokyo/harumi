#!/usr/bin/env python3
"""Generate all four CID → Unicode tables from Adobe's mapping-resources-pdf.

Usage: scripts/gen-cjk-tables.py <mapping-resources-pdf checkout>

The *_ucs.bin files store one varint per CID: zero for no scalar mapping,
otherwise zigzag(code point - previous code point - 1) + 1.
The *_seq.bin files store (CID as u16 BE, UTF-8 byte length as u8, UTF-8 text).
"""
import pathlib
import re
import sys

src = pathlib.Path(sys.argv[1]) / "pdf2unicode"
out = pathlib.Path(__file__).resolve().parent.parent / "src" / "cjk_cid"


def parse(path):
    text = path.read_text(encoding="ascii")
    for block in re.findall(r"beginbfchar(.*?)endbfchar", text, re.S):
        for cid, value in re.findall(r"<(\w+)> *<(\w+)>", block):
            yield int(cid, 16), bytes.fromhex(value).decode("utf-16-be")
    for block in re.findall(r"beginbfrange(.*?)endbfrange", text, re.S):
        for lo, hi, dst in re.findall(r"<(\w+)>\s*<(\w+)>\s*(<\w+>|\[[^\]]*\])", block):
            lo, hi = int(lo, 16), int(hi, 16)
            if dst.startswith("["):
                values = [bytes.fromhex(v) for v in re.findall(r"<(\w+)>", dst)]
                assert len(values) == hi - lo + 1
            else:
                start = int(dst[1:-1], 16)
                width = (len(dst) - 2) // 2
                values = [(start + i).to_bytes(width, "big") for i in range(hi - lo + 1)]
            for cid, value in enumerate(values, lo):
                yield cid, value.decode("utf-16-be")


def varint(value, buf):
    while value >= 0x80:
        buf.append((value & 0x7F) | 0x80)
        value >>= 7
    buf.append(value)


for collection in ("Japan1", "GB1", "CNS1", "Korea1"):
    entries = dict(parse(src / f"Adobe-{collection}-UCS2"))
    entries.pop(0, None)  # .notdef
    entries[1] = " "      # Preserve the ordinary space used by search and layout.
    if collection == "Japan1":
        # Preserve the ASCII interpretation of the half-width Roman set used
        # by H/EUC/RKSJ. In particular CID 231 is also an ordinary space.
        entries.update({cid: chr(0x20 + cid - 231) for cid in range(231, 326)})
    scalars = bytearray()
    sequences = bytearray()
    prev = 0
    for cid in range(max(entries) + 1):
        text = entries.get(cid, "")
        if len(text) == 1:
            cp = ord(text)
            delta = cp - prev - 1
            varint(((delta << 1) ^ (delta >> 63)) + 1, scalars)
            prev = cp
        else:
            varint(0, scalars)
            if text:
                encoded = text.encode()
                sequences += cid.to_bytes(2, "big") + bytes([len(encoded)]) + encoded
    (out / f"{collection.lower()}_ucs.bin").write_bytes(scalars)
    (out / f"{collection.lower()}_seq.bin").write_bytes(sequences)
    print(f"{collection}: {len(entries)} mappings, {len(scalars) + len(sequences)} bytes")
