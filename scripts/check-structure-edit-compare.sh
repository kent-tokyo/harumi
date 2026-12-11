#!/usr/bin/env bash
# Structure-editing comparison: harumi vs lopdf 0.48 vs pdf_oxide 0.3.78.
#
# Each engine applies the same edits (save unchanged, delete the first page,
# reverse the pages, append the document to itself, rotate page 1, compact
# save, incremental save) to every PDF of a SHA-256-pinned corpus through its
# public API. Poppler (`pdfinfo`, `pdftotext`) checks every output: no syntax
# errors, the expected page count and rotation, the same text on every page
# as its source page, and for incremental saves the original bytes as prefix.
#
# usage: scripts/check-structure-edit-compare.sh [output.json]
#
# CORPUS=render uses the 705-file pdf.js reference corpus
# (docs/fixtures/real-pdf-render-corpus.json) instead of the 16-file one;
# CORPUS_DIR evaluates your own PDFs.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
output_path="${1:-/tmp/harumi-structure-edit-compare.json}"
tool_root="$repo_root/tools/structure-edit-compare"
if [[ "${CORPUS:-}" == render ]]; then
    manifest="$repo_root/docs/fixtures/real-pdf-render-corpus.json"
    cache_name=real-pdf-render-corpus
else
    manifest="$repo_root/docs/fixtures/real-pdf-corpus.json"
    cache_name=real-pdf-corpus
fi

if [[ -z "${CORPUS_DIR:-}" ]]; then
    CORPUS_DIR="${HARUMI_CORPUS_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/harumi/$cache_name}"
    mkdir -p "$CORPUS_DIR"
    python3 - "$manifest" "$CORPUS_DIR" <<'PY'
import hashlib, json, pathlib, sys, urllib.request
from concurrent.futures import ThreadPoolExecutor
manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
out = pathlib.Path(sys.argv[2])
def fetch(entry):
    path = out / entry["name"]
    if path.exists() and hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"]:
        return
    data = urllib.request.urlopen(manifest["source"] + entry["name"], timeout=120).read()
    digest = hashlib.sha256(data).hexdigest()
    if digest != entry["sha256"]:
        sys.exit(f"checksum mismatch for {entry['name']}: {digest}")
    path.write_bytes(data)
with ThreadPoolExecutor(8) as pool:
    list(pool.map(fetch, manifest["files"]))
print(f"corpus ready: {len(manifest['files'])} files in {out}")
PY
fi

command -v pdfinfo >/dev/null && command -v pdftotext >/dev/null || {
    echo "pdfinfo and pdftotext (Poppler) are required" >&2
    exit 1
}

cargo build --release --manifest-path "$tool_root/Cargo.toml" --quiet
target_dir="${CARGO_TARGET_DIR:-$tool_root/target}"
if [[ "$target_dir" != /* ]]; then target_dir="$repo_root/$target_dir"; fi
"$target_dir/release/harumi-structure-edit-compare" "$CORPUS_DIR" "$output_path"
python3 "$repo_root/scripts/real-pdf-report.py" provenance "$output_path" release
