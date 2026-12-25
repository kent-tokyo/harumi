#!/usr/bin/env python3
"""Text extraction of 705 real PDFs, scored against Poppler's pdftotext.

Each file's score is the F1 of harumi's and pdftotext's words (NFKC, as
multisets). The check fails when the mean drops by more than MEAN_TOLERANCE,
when more files fail to open, or when a file that scored well loses text.

usage: scripts/check-extract-corpus.py [--update | --compare]

--compare scores pdf_oxide and unpdf the same way, next to harumi, and writes
docs/fixtures/extract-corpus-compare.json.
env:   CORPUS_DIR (default: the render comparison's download cache)
"""

import hashlib
import json
import os
import pathlib
import subprocess
import sys
import unicodedata
import urllib.parse
import urllib.request
from collections import Counter
from concurrent.futures import ThreadPoolExecutor

MEAN_TOLERANCE = 0.005
FILE_TOLERANCE = 0.2
MIN_REFERENCE_WORDS = 5

ROOT = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "docs/fixtures/real-pdf-render-corpus.json"
BASELINE = ROOT / "docs/fixtures/extract-corpus.json"


def download(corpus: pathlib.Path) -> list[pathlib.Path]:
    manifest = json.loads(MANIFEST.read_text())

    def fetch(entry):
        path = corpus / entry["name"]
        if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != entry["sha256"]:
            url = manifest["source"] + urllib.parse.quote(entry["name"])
            data = urllib.request.urlopen(url, timeout=60).read()
            if hashlib.sha256(data).hexdigest() != entry["sha256"]:
                sys.exit(f"checksum mismatch for {entry['name']}")
            path.write_bytes(data)
        return path

    corpus.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(8) as pool:
        return list(pool.map(fetch, manifest["files"]))


def run(command):
    try:
        done = subprocess.run(command, capture_output=True, timeout=30)
    except subprocess.TimeoutExpired:
        return False, ""
    return done.returncode == 0, done.stdout.decode("utf-8", "replace")


def words(text):
    return Counter(unicodedata.normalize("NFKC", text).split())


def compare(files):
    tool = ROOT / "tools/real-pdf-extract-compare"
    subprocess.run(
        ["cargo", "build", "--release", "--quiet", "--bin", "text",
         "--manifest-path", str(tool / "Cargo.toml")],
        check=True,
    )
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", tool / "target"))
    binary = str((ROOT / target / "release/text").resolve())
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        references = list(pool.map(
            lambda path: words(run(["pdftotext", "-enc", "UTF-8", str(path), "-"])[1]), files))
    scored = [(path, want) for path, want in zip(files, references)
              if sum(want.values()) >= MIN_REFERENCE_WORDS]
    engines = {}
    for engine in ("harumi", "pdf_oxide", "unpdf"):
        def score(item):
            path, want = item
            ok, text = run([binary, engine, str(path)])
            got = words(text)
            total = sum(want.values()) + sum(got.values())
            return 2 * sum((want & got).values()) / total

        def opens(path):
            return run([binary, engine, str(path)])[0]

        with ThreadPoolExecutor(os.cpu_count()) as pool:
            scores = list(pool.map(score, scored))
            opened = list(pool.map(opens, files))
        engines[engine] = {
            "mean_word_f1": round(sum(scores) / len(scores), 4),
            "failed_files": sorted(p.name for p, ok in zip(files, opened) if not ok),
        }
        print(f"{engine}: mean word F1 {engines[engine]['mean_word_f1']:.4f}, "
              f"{len(engines[engine]['failed_files'])} failed")
    report = {"files": len(files), "scored_files": len(scored), "engines": engines}
    (ROOT / "docs/fixtures/extract-corpus-compare.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=1) + "\n")


def main():
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache"))
    corpus = pathlib.Path(os.environ.get("CORPUS_DIR") or cache / "harumi/real-pdf-render-corpus")
    files = download(corpus)
    if "--compare" in sys.argv:
        compare(files)
        return
    subprocess.run(
        ["cargo", "build", "--release", "--quiet", "--example", "extract_text"],
        cwd=ROOT,
        check=True,
    )
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    binary = str((ROOT / target / "release/examples/extract_text").resolve())

    def score(path):
        _, reference = run(["pdftotext", "-enc", "UTF-8", str(path), "-"])
        ok, text = run([binary, str(path)])
        want, got = words(reference), words(text)
        total = sum(want.values()) + sum(got.values())
        f1 = None
        if sum(want.values()) >= MIN_REFERENCE_WORDS:
            f1 = round(2 * sum((want & got).values()) / total, 4)
        return path.name, ok, f1

    with ThreadPoolExecutor(os.cpu_count()) as pool:
        results = list(pool.map(score, files))
    scores = {name: f1 for name, _, f1 in results if f1 is not None}
    report = {
        "files": len(files),
        "scored_files": len(scores),
        "failed_files": sorted(name for name, ok, _ in results if not ok),
        "mean_word_f1": round(sum(scores.values()) / len(scores), 4),
        "scores": dict(sorted(scores.items())),
    }
    print(
        f"{report['scored_files']} of {report['files']} files scored, mean word F1 "
        f"{report['mean_word_f1']:.4f}, {len(report['failed_files'])} failed"
    )
    if "--update" in sys.argv:
        BASELINE.write_text(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
        return
    baseline = json.loads(BASELINE.read_text())
    problems = []
    if report["mean_word_f1"] < baseline["mean_word_f1"] - MEAN_TOLERANCE:
        problems.append(f"mean word F1 fell from {baseline['mean_word_f1']}")
    for name in set(report["failed_files"]) - set(baseline["failed_files"]):
        problems.append(f"{name} no longer opens")
    for name, old in baseline["scores"].items():
        if scores.get(name, 0.0) < old - FILE_TOLERANCE:
            problems.append(f"{name}: {old} -> {scores.get(name)}")
    if problems:
        sys.exit("extraction regressed:\n  " + "\n  ".join(sorted(problems)))
    print("no regression")


if __name__ == "__main__":
    main()
