#!/usr/bin/env bash
# Same-corpus page rendering comparison: harumi vs Pdfium vs Poppler.
#
# Downloads (and caches) the pinned corpus from
# docs/fixtures/real-pdf-render-corpus.json and a pinned Pdfium build, renders
# up to MAX_PAGES pages of every PDF with all three renderers at the same
# pixel size, and writes a JSON report stamped with provenance.
#
# usage: scripts/check-real-pdf-render-compare.sh [output.json]
# env:   CORPUS_DIR, PDFIUM_LIBRARY_PATH (skip the Pdfium download),
#        HARUMI_CJK_FALLBACK (CJK font file for harumi; defaults to the
#        system Japanese font fc-match picks, as Pdfium and Poppler use one),
#        SCALE (default 1.5), MAX_PAGES (default 3), DIFF_DIR (side-by-side
#        PNGs of disagreeing pages)
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
output_path="${1:-/tmp/harumi-real-pdf-render-compare.json}"
tool_root="$repo_root/tools/real-pdf-render-compare"
manifest="$repo_root/docs/fixtures/real-pdf-render-corpus.json"
cache="${HARUMI_CORPUS_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/harumi}"
command -v pdftoppm >/dev/null || { echo "pdftoppm (Poppler) is required" >&2; exit 1; }

# Pdfium: bblanchon/pdfium-binaries chromium/8125 (the API level pdfium-render
# 0.9.6 binds), linux x64.
pdfium_url="https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8125/pdfium-linux-x64.tgz"
pdfium_sha256="e1c3ce6e270cb5e0c20816b379ad9f2c1309972697c505f508de92bf5e7d6659"
if [[ -z "${PDFIUM_LIBRARY_PATH:-}" ]]; then
    pdfium_dir="$cache/pdfium-8125"
    if [[ ! -f "$pdfium_dir/lib/libpdfium.so" ]]; then
        mkdir -p "$pdfium_dir"
        curl --fail --location --silent --show-error "$pdfium_url" --output "$pdfium_dir/pdfium.tgz"
        printf '%s  %s\n' "$pdfium_sha256" "$pdfium_dir/pdfium.tgz" | sha256sum --check --status
        tar xzf "$pdfium_dir/pdfium.tgz" -C "$pdfium_dir"
    fi
    export PDFIUM_LIBRARY_PATH="$pdfium_dir/lib/libpdfium.so"
fi

if [[ -z "${CORPUS_DIR:-}" ]]; then
    CORPUS_DIR="$cache/real-pdf-render-corpus"
    mkdir -p "$CORPUS_DIR"
    python3 - "$manifest" "$CORPUS_DIR" <<'PY'
import hashlib, json, pathlib, sys, time, urllib.request
manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
out = pathlib.Path(sys.argv[2])
skipped = []
for entry in manifest["files"]:
    path = out / entry["name"]
    if path.exists() and hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"]:
        continue
    for attempt in range(4):
        try:
            data = urllib.request.urlopen(manifest["source"] + entry["name"], timeout=60).read()
            break
        except OSError:
            time.sleep(2 ** attempt)
    else:
        skipped.append(entry["name"])
        continue
    if hashlib.sha256(data).hexdigest() != entry["sha256"]:
        skipped.append(entry["name"])
        continue
    path.write_bytes(data)
if skipped:
    print(f"skipped {len(skipped)} files (download or checksum failure): {skipped}", file=sys.stderr)
PY
fi

if [[ -z "${HARUMI_CJK_FALLBACK:-}" ]] && command -v fc-match >/dev/null; then
    cjk="$(fc-match -f '%{file}' 'sans:lang=ja' 2>/dev/null || true)"
    if [[ -f "$cjk" ]]; then export HARUMI_CJK_FALLBACK="$cjk"; fi
fi

cargo build --release --manifest-path "$tool_root/Cargo.toml" --quiet
target_dir="${CARGO_TARGET_DIR:-$tool_root/target}"
if [[ "$target_dir" != /* ]]; then target_dir="$repo_root/$target_dir"; fi
args=("$CORPUS_DIR" "$output_path" --scale "${SCALE:-1.5}" --max-pages "${MAX_PAGES:-3}")
if [[ -n "${DIFF_DIR:-}" ]]; then args+=(--diff-dir "$DIFF_DIR"); fi
"$target_dir/release/harumi-real-pdf-render-compare" "${args[@]}"

python3 "$repo_root/scripts/real-pdf-report.py" provenance "$output_path" release
python3 - "$output_path" "$(pdftoppm -v 2>&1 | head -1)" "$PDFIUM_LIBRARY_PATH" <<'PY'
import hashlib, json, os, pathlib, sys
path = pathlib.Path(sys.argv[1])
report = json.loads(path.read_text())
lib = pathlib.Path(sys.argv[3])
version = lib.parent.parent / "VERSION"
report["provenance"]["harumi_features"] = "render-full (render, jpx, jbig2, standard-fonts)"
report["provenance"]["pdfium"] = {
    "binding": "pdfium-render 0.9.6",
    "build": version.read_text().split() if version.exists() else None,
    "library_sha256": hashlib.sha256(lib.read_bytes()).hexdigest(),
}
report["provenance"]["poppler"] = sys.argv[2]
cjk = os.environ.get("HARUMI_CJK_FALLBACK")
report["provenance"]["harumi_cjk_fallback"] = (
    {"file": pathlib.Path(cjk).name, "sha256": hashlib.sha256(pathlib.Path(cjk).read_bytes()).hexdigest()}
    if cjk else None
)
path.write_text(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
PY
