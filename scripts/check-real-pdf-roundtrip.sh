#!/usr/bin/env bash
# Real-PDF round-trip evaluation: extract -> replace -> save -> re-extract -> render.
#
# Downloads the pinned corpus listed in docs/fixtures/real-pdf-corpus.json
# (verified by SHA-256) into a cache directory, or uses CORPUS_DIR when set to
# evaluate your own PDFs, then writes a JSON report.
#
# usage: scripts/check-real-pdf-roundtrip.sh [output.json]
#
# PROFILE=debug builds the tool without optimizations (faster to build, used
# in CI). CHECK=1 fails when the report regresses against the committed
# docs/fixtures/real-pdf-roundtrip.json (see scripts/real-pdf-report.py).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
output_path="${1:-/tmp/harumi-real-pdf-roundtrip.json}"
font_path="${FONT_PATH:-$repo_root/tests/fixtures/NotoSansJP-Regular.ttf}"
tool_root="$repo_root/tools/real-pdf-roundtrip"
manifest="$repo_root/docs/fixtures/real-pdf-corpus.json"

if [[ -z "${CORPUS_DIR:-}" ]]; then
    CORPUS_DIR="${HARUMI_CORPUS_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/harumi/real-pdf-corpus}"
    mkdir -p "$CORPUS_DIR"
    python3 - "$manifest" "$CORPUS_DIR" <<'PY'
import hashlib, json, pathlib, sys, time, urllib.error, urllib.request

def fetch(url):
    # The corpus host now and then answers 503 or 429 when it is busy.
    for attempt in range(5):
        try:
            return urllib.request.urlopen(url, timeout=60).read()
        except urllib.error.HTTPError as error:
            if attempt == 4 or error.code != 429 and error.code < 500:
                raise
        except urllib.error.URLError:
            if attempt == 4:
                raise
        time.sleep(10 * 2**attempt)

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
out = pathlib.Path(sys.argv[2])
for entry in manifest["files"]:
    path = out / entry["name"]
    if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != entry["sha256"]:
        data = fetch(manifest["source"] + entry["name"])
        digest = hashlib.sha256(data).hexdigest()
        if digest != entry["sha256"]:
            sys.exit(f"checksum mismatch for {entry['name']}: {digest}")
        path.write_bytes(data)
print(f"corpus ready: {len(manifest['files'])} files in {out}")
PY
fi

profile="${PROFILE:-release}"
profile_flag=(--release)
[[ "$profile" == debug ]] && profile_flag=()
cargo build "${profile_flag[@]}" --manifest-path "$tool_root/Cargo.toml" --quiet
target_dir="${CARGO_TARGET_DIR:-$tool_root/target}"
if [[ "$target_dir" != /* ]]; then target_dir="$repo_root/$target_dir"; fi
"$target_dir/$profile/harumi-real-pdf-roundtrip" "$CORPUS_DIR" "$font_path" "$output_path"
python3 "$repo_root/scripts/real-pdf-report.py" provenance "$output_path" "$profile"
python3 - "$output_path" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
for name, s in report["summary"].items():
    print(f"{name}: matched {s['matched']}/{s['targets']}, extracted {s['new_text_extracted']}, "
          f"untouched moved {s['untouched_moved']}/{s['untouched_fragments']} "
          f"(max {s['max_untouched_drift_pt']:.2f} pt), lost {s['untouched_lost']}, "
          f"object loss pages {s['pages_with_object_loss']}")
e = report["extraction_summary"]
print(f"extraction: {e['pages']} pages, {e['pages_without_text']} without text, {e['pages_with_cjk_text']} with CJK text, {e['load_errors']} load errors")
r = report["render_summary"]
print(f"render: {r['pages']} pages, {r['failed']} failed, {r['pages_with_warnings']} with warnings, "
      f"median {r['median_ms']:.1f} ms, p95 {r['p95_ms']:.1f} ms")
PY
if [[ "${CHECK:-0}" == 1 ]]; then
    python3 "$repo_root/scripts/real-pdf-report.py" check-roundtrip "$output_path" \
        "$repo_root/docs/fixtures/real-pdf-roundtrip.json"
fi
