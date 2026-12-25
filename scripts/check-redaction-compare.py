#!/usr/bin/env python3
"""Redacts the first page of every corpus PDF with harumi and pdf_oxide.

One region covering the whole page is redacted, and Poppler's pdftotext reads
page 1 of the saved file. Files that an engine cannot open (or that are
encrypted) are left out for both. Outcomes per file:

  redacted  saved, and no text is left on the page
  refused   the engine returned an error instead of saving
  leaked    saved, but text can still be extracted
  crashed   the engine panicked or ran longer than TIMEOUT seconds

usage: scripts/check-redaction-compare.py [output.json]
env:   CORPUS_DIR (default: the render comparison's download cache)
"""

import collections
import concurrent.futures
import json
import os
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
TOOL = ROOT / "tools/redaction-compare"
ENGINES = ("harumi", "pdf_oxide")
TIMEOUT = 60


def main():
    output = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else
                          ROOT / "docs/fixtures/redaction-compare.json")
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache"))
    corpus = pathlib.Path(os.environ.get("CORPUS_DIR") or cache / "harumi/real-pdf-render-corpus")
    files = sorted(corpus.glob("*.pdf"))
    if not files:
        sys.exit(f"no PDFs in {corpus}; run scripts/check-extract-corpus.py first")
    subprocess.run(["cargo", "build", "--release", "--quiet", "--manifest-path",
                    str(TOOL / "Cargo.toml")], check=True)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", TOOL / "target"))
    binary = str((ROOT / target / "release/harumi-redaction-compare").resolve())

    with tempfile.TemporaryDirectory() as out:
        def redact(engine, path):
            saved = pathlib.Path(out) / f"{engine}-{path.name}"
            try:
                code = subprocess.run([binary, engine, str(path), str(saved)],
                                      capture_output=True, timeout=TIMEOUT).returncode
            except subprocess.TimeoutExpired:
                return "crashed"
            if code != 0:
                return {2: "unopened", 3: "refused"}.get(code, "crashed")
            text = subprocess.run(["pdftotext", "-f", "1", "-l", "1", str(saved), "-"],
                                  capture_output=True, timeout=TIMEOUT).stdout
            saved.unlink()
            return "leaked" if text.strip() else "redacted"

        with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
            results = {engine: list(pool.map(lambda p: redact(engine, p), files))
                       for engine in ENGINES}

    kept = [i for i in range(len(files))
            if all(results[e][i] != "unopened" for e in ENGINES)]
    report = {"files": len(kept), "engines": {}}
    for engine in ENGINES:
        counts = collections.Counter(results[engine][i] for i in kept)
        report["engines"][engine] = {
            key: counts[key] for key in ("redacted", "refused", "leaked", "crashed")}
        report["engines"][engine]["leaked_files"] = [
            files[i].name for i in kept if results[engine][i] == "leaked"]
        print(engine, dict(counts))
    output.write_text(json.dumps(report, indent=1) + "\n")


if __name__ == "__main__":
    main()
