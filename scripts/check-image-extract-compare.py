#!/usr/bin/env python3
"""Compare image extraction of harumi and pdf_oxide on the real-PDF corpus.

The reference is Pdfium: every image object on a page (also inside form
XObjects), decoded without its soft mask. An engine recovers an image when it
returns one on the same page with the same size and nearly the same pixels.
Equal images on one page count once.

usage: scripts/check-image-extract-compare.py [--update]
  CORPUS_DIR  directory with the PDFs (default: the render corpus cache)
  KEEP_DIR    keep the engines' output here

Needs: pip install pypdfium2 pillow
"""

import collections
import concurrent.futures
import hashlib
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time

import pypdfium2 as pdfium
import pypdfium2.raw as raw
from PIL import Image, ImageChops, ImageStat

ROOT = pathlib.Path(__file__).resolve().parent.parent
BASELINE = ROOT / "docs/fixtures/image-extract-compare.json"
TOOL = ROOT / "tools/image-extract-compare"
ENGINES = ("harumi", "pdf_oxide")
MAX_PAGES = 30
MAX_PIXELS = 40_000_000
# Largest mean difference per channel (of 255) that still counts as equal:
# CMYK and ICC conversions differ between engines.
TOLERANCE = 16
Image.MAX_IMAGE_PIXELS = None


def reference(path):
    """{page: [(image, kind)]} as Pdfium decodes them."""
    out = {}
    document = pdfium.PdfDocument(path)
    for index in range(min(len(document), MAX_PAGES)):
        seen = {}
        page = document[index]
        for obj in page.get_objects(filter=[raw.FPDF_PAGEOBJ_IMAGE], max_depth=15):
            try:
                width, height = obj.get_px_size()
                if not 0 < width * height <= MAX_PIXELS:
                    continue
                image = obj.get_bitmap(render=False).to_pil().convert("RGB")
                filters = obj.get_filters() or ["none"]
            except Exception:
                continue
            seen[(image.size, hashlib.sha256(image.tobytes()).digest())] = (image, filters[-1])
        if seen:
            out[index + 1] = list(seen.values())
    return out


def difference(a, b):
    return max(ImageStat.Stat(ImageChops.difference(a, b)).mean)


def bilevel(image):
    colors = image.getcolors(2)
    return colors is not None


def same(want, got):
    if want.size != got.size:
        return False
    if difference(want, got) <= TOLERANCE:
        return True
    # The polarity of a stencil mask is not defined outside the page.
    return bilevel(want) and difference(want, ImageChops.invert(got)) <= TOLERANCE


def judge(args):
    path, dirs = args
    try:
        pages = reference(path)
    except Exception:
        return path.name, None
    if not pages:
        return path.name, None
    result = {}
    for engine, directory in dirs.items():
        rows = []
        for page, wanted in pages.items():
            files = sorted(directory.glob(f"{page}-*"))[:500]
            got = []
            for file in files:
                try:
                    image = Image.open(file)
                    if image.mode in ("RGBA", "LA", "PA"):
                        image = image.convert("RGBA").convert("RGB")
                    got.append(image.convert("RGB"))
                except Exception:
                    pass
            for image, kind in wanted:
                hit = next((i for i, g in enumerate(got) if same(image, g)), None)
                if hit is not None:
                    got.pop(hit)
                rows.append((kind, page, image.size, hit is not None))
        result[engine] = rows
    return path.name, result


def judge_apart(job):
    """`judge` in a process of its own: Pdfium can crash on broken files."""
    path, dirs = job
    command = [sys.executable, "-B", __file__, "--judge", str(path),
               *(str(d) for d in dirs.values())]
    try:
        done = subprocess.run(command, timeout=120, capture_output=True)
        return path.name, json.loads(done.stdout or "null")
    except subprocess.TimeoutExpired:
        return path.name, None


def extract(command):
    try:
        subprocess.run(command, timeout=120, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        pass


def main():
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache"))
    corpus = pathlib.Path(os.environ.get("CORPUS_DIR") or cache / "harumi/real-pdf-render-corpus")
    subprocess.run(["cargo", "build", "--release", "--quiet", "--manifest-path",
                    str(TOOL / "Cargo.toml")], check=True)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", TOOL / "target"))
    binary = target / "release/harumi-image-extract-compare"
    files = sorted(corpus.glob("*.pdf"))
    report = {"files": 0, "engines": {}}
    with tempfile.TemporaryDirectory() as out:
        out = pathlib.Path(os.environ.get("KEEP_DIR") or out)
        seconds = {}
        for engine in ENGINES:
            start = time.time()
            with concurrent.futures.ThreadPoolExecutor(4) as pool:
                list(pool.map(extract, [[str(binary), engine, str(f), str(out / engine / f.stem)]
                                        for f in files]))
            seconds[engine] = round(time.time() - start, 1)
        jobs = [(f, {e: out / e / f.stem for e in ENGINES}) for f in files]
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            results = {n: r for n, r in pool.map(judge_apart, jobs) if r}
    report["files"] = len(results)
    for engine in ENGINES:
        kinds = collections.defaultdict(lambda: {"images": 0, "recovered": 0})
        failed = {}
        for name, result in results.items():
            for kind, page, size, ok in result[engine]:
                kinds[kind]["images"] += 1
                kinds[kind]["recovered"] += ok
                if not ok:
                    failed.setdefault(name, []).append(f"p{page} {size[0]}x{size[1]} {kind}")
        total = {k: sum(v[k] for v in kinds.values()) for k in ("images", "recovered")}
        failed = {k: v[:10] for k, v in failed.items()}
        report["engines"][engine] = {"total": total, "filters": dict(sorted(kinds.items())),
                                     "failed": failed}
        print(engine, total, f"{seconds[engine]}s",
              {k: f"{v['recovered']}/{v['images']}" for k, v in sorted(kinds.items())})
    if "--update" in sys.argv:
        BASELINE.write_text(json.dumps(report, indent=2) + "\n")
    elif BASELINE.exists():
        before = json.loads(BASELINE.read_text())["engines"]["harumi"]["total"]
        if report["engines"]["harumi"]["total"]["recovered"] < before["recovered"]:
            sys.exit("harumi regressed")
        print("no regression")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--judge"]:
        paths = [pathlib.Path(a) for a in sys.argv[2:]]
        print(json.dumps(judge((paths[0], dict(zip(ENGINES, paths[1:]))))[1]))
    else:
        main()
