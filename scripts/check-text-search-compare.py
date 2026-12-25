#!/usr/bin/env python3
"""Compare text search of harumi and pdf_oxide on the real-PDF corpus.

The reference is Pdfium: words, two-word phrases (also across a line break)
and CJK character pairs are picked from its page text, and its own search says
how often and where each one occurs. An engine finds a match when its boxes
cover most of Pdfium's without being much larger. Matches that Pdfium does not
have count as extra.

usage: scripts/check-text-search-compare.py [--update]
  CORPUS_DIR  directory with the PDFs (default: the render corpus cache)
  KEEP_DIR    keep the queries and the engines' output here

Needs: pip install pypdfium2
"""

import collections
import concurrent.futures
import ctypes
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time

import pypdfium2 as pdfium
import pypdfium2.raw as raw

ROOT = pathlib.Path(__file__).resolve().parent.parent
BASELINE = ROOT / "docs/fixtures/text-search-compare.json"
TOOL = ROOT / "tools/text-search-compare"
ENGINES = ("harumi", "pdf_oxide")
MAX_PAGES = 5
WORD = re.compile(r"[^\W\d_]{3,}")
CJK = re.compile(r"[\u3041-\u30ff\u3400-\u9fff\uac00-\ud7af]{2,}")


def spread(items, count):
    items = list(dict.fromkeys(items))
    step = max(1, len(items) // count)
    return items[::step][:count]


def queries(text):
    """[(kind, query)] for one page of Pdfium text."""
    if any(c in text for c in "\ufffd\ufffe\uffff"):
        text = re.sub("[\ufffd-\uffff]", "\n\n", text)
    latin = [w for w in WORD.findall(text) if not CJK.search(w)]
    out = [("word", w) for w in spread(latin, 6)]
    pair = r"(?<!\w)([^\W\d_]{2,})%s([^\W\d_]{2,})(?!\w)"
    phrases = [f"{a} {b}" for a, b in re.findall(pair % " ", text) if not CJK.search(a + b)]
    out += [("phrase", p) for p in spread(phrases, 4)]
    wrapped = [f"{a} {b}" for a, b in re.findall(pair % "\r\n", text) if not CJK.search(a + b)]
    out += [("line break", p) for p in spread(wrapped, 2)]
    out += [("cjk", run[:2]) for run in spread(CJK.findall(text), 4)]
    return out


def local(page, box):
    """A box in PDF space as displayed: rotated and relative to the crop box."""
    width, height = page.get_size()
    scale = 100
    points = []
    for x, y in ((box[0], box[1]), (box[2], box[3])):
        dx, dy = ctypes.c_int(), ctypes.c_int()
        raw.FPDF_PageToDevice(page, 0, 0, round(width * scale), round(height * scale), 0,
                              x, y, dx, dy)
        points.append((dx.value / scale, height - dy.value / scale))
    (ax, ay), (bx, by) = points
    return [min(ax, bx), min(ay, by), max(ax, bx), max(ay, by)]


def reference(path):
    """[(kind, page, query, [match]))]; a match is its boxes in both spaces."""
    out = []
    document = pdfium.PdfDocument(path)
    for index in range(min(len(document), MAX_PAGES)):
        page = document[index]
        text = page.get_textpage()
        for kind, query in queries(text.get_text_range()):
            hits = []
            search = text.search(query)
            while found := search.get_next():
                boxes = [text.get_rect(i) for i in range(text.count_rects(*found))]
                boxes = [b for b in boxes if b[2] > b[0] and b[3] > b[1]]
                if boxes:
                    hits.append([boxes, [local(page, b) for b in boxes]])
            if hits:
                out.append([kind, index + 1, query, hits])
    return out


def area(box):
    return max(0, box[2] - box[0]) * max(0, box[3] - box[1])


def covers(want, got):
    """`got` covers `want` and is not much larger."""
    shared = sum(area([max(w[0], g[0]), max(w[1], g[1]), min(w[2], g[2]), min(w[3], g[3])])
                 for w in want for g in got)
    size = sum(map(area, want))
    return shared >= 0.6 * size and sum(map(area, got)) <= 4 * size


def score(want, got):
    """(found, extra) for one query; `got` may use either space."""
    best = (0, len(got))
    for space in (0, 1):
        left = list(got)
        for hit in want:
            match = next((g for g in left if covers(hit[space], g)), None)
            if match is not None:
                left.remove(match)
        best = max(best, (len(got) - len(left), len(left)), key=lambda s: s[0])
    return best


def apart(path):
    """`reference` in a process of its own: Pdfium can crash on broken files."""
    try:
        done = subprocess.run([sys.executable, "-B", __file__, "--reference", str(path)],
                              timeout=120, capture_output=True)
        return json.loads(done.stdout or "[]")
    except (subprocess.TimeoutExpired, ValueError):
        return []


def run(command):
    try:
        done = subprocess.run(command, timeout=120, capture_output=True)
        return json.loads(done.stdout or "null")
    except (subprocess.TimeoutExpired, ValueError):
        return None


def main():
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache"))
    corpus = pathlib.Path(os.environ.get("CORPUS_DIR") or cache / "harumi/real-pdf-render-corpus")
    subprocess.run(["cargo", "build", "--release", "--quiet", "--manifest-path",
                    str(TOOL / "Cargo.toml")], check=True)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", TOOL / "target"))
    binary = target / "release/harumi-text-search-compare"
    files = sorted(corpus.glob("*.pdf"))
    with tempfile.TemporaryDirectory() as out, concurrent.futures.ThreadPoolExecutor(4) as pool:
        out = pathlib.Path(os.environ.get("KEEP_DIR") or out)
        out.mkdir(parents=True, exist_ok=True)
        wanted = {f: r for f, r in zip(files, pool.map(apart, files)) if r}
        for file, rows in wanted.items():
            (out / f"{file.stem}.json").write_text(json.dumps([[p, q] for _, p, q, _ in rows]))
        report = {"files": len(wanted), "engines": {}}
        for engine in ENGINES:
            start = time.time()
            answers = list(pool.map(run, [[str(binary), engine, str(f), str(out / f"{f.stem}.json")]
                                          for f in wanted]))
            seconds = round(time.time() - start, 1)
            kinds = collections.defaultdict(lambda: {"matches": 0, "found": 0, "extra": 0})
            failed = {}
            for (file, rows), answer in zip(wanted.items(), answers):
                for (kind, page, query, hits), got in zip(rows, answer or [[]] * len(rows)):
                    found, extra = score(hits, got)
                    kinds[kind]["matches"] += len(hits)
                    kinds[kind]["found"] += found
                    kinds[kind]["extra"] += extra
                    if found < len(hits) or extra:
                        failed.setdefault(file.name, []).append(
                            f"p{page} {query!r} {found}/{len(hits)} +{extra}")
            total = {k: sum(v[k] for v in kinds.values()) for k in ("matches", "found", "extra")}
            report["engines"][engine] = {"total": total, "kinds": dict(sorted(kinds.items())),
                                         "failed": {k: v[:5] for k, v in failed.items()}}
            print(engine, total, f"{seconds}s",
                  {k: f"{v['found']}/{v['matches']} +{v['extra']}" for k, v in sorted(kinds.items())})
    if "--update" in sys.argv:
        BASELINE.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    elif BASELINE.exists():
        before = json.loads(BASELINE.read_text())["engines"]["harumi"]["total"]
        now = report["engines"]["harumi"]["total"]
        if now["found"] < before["found"] or now["extra"] > before["extra"]:
            sys.exit("harumi regressed")
        print("no regression")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--reference"]:
        print(json.dumps(reference(sys.argv[2])))
    else:
        main()
