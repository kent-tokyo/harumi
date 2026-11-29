#!/usr/bin/env bash
# Same-corpus extraction comparison: harumi vs pdf_oxide vs unpdf.
#
# Uses the pinned corpus from docs/fixtures/real-pdf-corpus.json (downloaded
# and verified by scripts/check-real-pdf-roundtrip.sh's cache) or CORPUS_DIR,
# builds a Poppler `pdftotext` reference, and writes a JSON report.
#
# usage: scripts/check-real-pdf-extract-compare.sh [output.json]
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
output_path="${1:-/tmp/harumi-real-pdf-extract-compare.json}"
tool_root="$repo_root/tools/real-pdf-extract-compare"
manifest="$repo_root/docs/fixtures/real-pdf-corpus.json"
command -v pdftotext >/dev/null || { echo "pdftotext (Poppler) is required" >&2; exit 1; }

if [[ -z "${CORPUS_DIR:-}" ]]; then
    CORPUS_DIR="${HARUMI_CORPUS_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/harumi/real-pdf-corpus}"
    mkdir -p "$CORPUS_DIR"
    python3 - "$manifest" "$CORPUS_DIR" <<'PY'
import hashlib, json, pathlib, sys, urllib.request
manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
out = pathlib.Path(sys.argv[2])
for entry in manifest["files"]:
    path = out / entry["name"]
    if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != entry["sha256"]:
        data = urllib.request.urlopen(manifest["source"] + entry["name"], timeout=60).read()
        if hashlib.sha256(data).hexdigest() != entry["sha256"]:
            sys.exit(f"checksum mismatch for {entry['name']}")
        path.write_bytes(data)
PY
fi

ref_dir="$(mktemp -d /tmp/harumi-extract-ref.XXXXXX)"
trap 'rm -rf "$ref_dir"' EXIT
for pdf in "$CORPUS_DIR"/*.pdf; do
    name="$(basename "${pdf%.pdf}")"
    pdftotext -enc UTF-8 "$pdf" "$ref_dir/$name.txt" 2>/dev/null || : > "$ref_dir/$name.txt"
done

cargo build --release --manifest-path "$tool_root/Cargo.toml" --quiet
target_dir="${CARGO_TARGET_DIR:-$tool_root/target}"
if [[ "$target_dir" != /* ]]; then target_dir="$repo_root/$target_dir"; fi
"$target_dir/release/harumi-real-pdf-extract-compare" "$CORPUS_DIR" "$ref_dir" "$output_path" \
    "${TRUTH:-$repo_root/docs/fixtures/real-pdf-extract-truth.json}" 2>/dev/null
python3 "$repo_root/scripts/real-pdf-report.py" provenance "$output_path" release
python3 - "$output_path" "$(pdftotext -v 2>&1 | head -1)" <<'PY'
import json, sys
path = sys.argv[1]
report = json.load(open(path))
report["reference_version"] = sys.argv[2]
json.dump(report, open(path, "w"), ensure_ascii=False, indent=2)
open(path, "a").write("\n")
for name, s in report["backends"].items():
    print(f"{name} {s['version']}: char recall {s['char_recall']:.3f}, precision "
          f"{s['char_precision']:.3f}, errors {s['errors']}, total median {s['total_median_ms']:.1f} ms")
q = report.get("quality")
if q:
    for name, s in q["backends"].items():
        print(f"{name} quality over {s['pages']} truth pages: order {s['order']:.3f}, "
              f"words F1 {s['words_f1']:.3f}, lines F1 {s['lines_f1']:.3f}, errors {s['errors']}")
PY
