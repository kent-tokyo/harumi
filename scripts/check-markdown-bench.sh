#!/usr/bin/env bash
# Markdown extraction on opendataloader-bench (200 PDFs with hand-written
# Markdown), scored by the benchmark's own evaluator: harumi vs pdf_oxide vs
# unpdf. Fails when a harumi score drops below the committed report.
#
# usage: scripts/check-markdown-bench.sh [--update]
# needs: git, python3 with apted, rapidfuzz, beautifulsoup4 and lxml
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
report="$repo_root/docs/fixtures/markdown-bench.json"
commit=7af1d8f4d0c09f51ea1a5c6ba5f66e993286d109
bench="${BENCH_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/harumi/opendataloader-bench}"

if [[ ! -d "$bench/.git" ]]; then
    git init -q "$bench"
    git -C "$bench" remote add origin https://github.com/opendataloader-project/opendataloader-bench
fi
git -C "$bench" cat-file -e "$commit" 2>/dev/null ||
    GIT_LFS_SKIP_SMUDGE=1 git -C "$bench" fetch -q --depth 1 origin "$commit"
GIT_LFS_SKIP_SMUDGE=1 git -C "$bench" checkout -q -f "$commit"

tool="$repo_root/tools/real-pdf-extract-compare"
cargo build --release --manifest-path "$tool/Cargo.toml" --bin markdown --quiet
target_dir="${CARGO_TARGET_DIR:-$tool/target}"
if [[ "$target_dir" != /* ]]; then target_dir="$repo_root/$target_dir"; fi
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
"$target_dir/release/markdown" "$bench/pdfs" "$out" 2>/dev/null

for engine in harumi pdf_oxide unpdf; do
    python3 "$bench/src/evaluator.py" --ground-truth-dir "$bench/ground-truth/markdown" \
        --prediction-root "$out" --engine "$engine" --log-level ERROR >/dev/null &
done
wait

python3 - "$out" "$report" "$commit" "${1:-}" <<'PY'
import json, pathlib, sys

out, report, commit, mode = sys.argv[1:]
keys = {"overall": "overall", "reading_order": "nid", "tables": "teds", "headings": "mhs"}
# The tuning used the documents with even positions only; the others are
# reported apart so that overfitting shows.
result = {"benchmark": "opendataloader-bench", "commit": commit, "engines": {}}
for engine in ("harumi", "pdf_oxide", "unpdf"):
    documents = json.loads((pathlib.Path(out) / engine / "evaluation.json").read_text())["documents"]
    documents.sort(key=lambda d: d["document_id"])
    result["engines"][engine] = {}
    for split, chosen in (("all", documents), ("tuned", documents[0::2]), ("held_out", documents[1::2])):
        scores = {}
        for name, key in keys.items():
            values = [d["scores"][key] for d in chosen if d["scores"][key] is not None]
            scores[name] = round(sum(values) / len(values), 3)
        result["engines"][engine][split] = scores
for engine, splits in result["engines"].items():
    print(engine, " ".join(f"{k} {v:.3f}" for k, v in splits["all"].items()),
          f"(held out {splits['held_out']['overall']:.3f})")
path = pathlib.Path(report)
if mode == "--update":
    path.write_text(json.dumps(result, indent=2) + "\n")
    sys.exit()
baseline = json.loads(path.read_text())["engines"]["harumi"]["all"]
worse = [k for k, v in result["engines"]["harumi"]["all"].items() if v < baseline[k] - 0.002]
if worse:
    sys.exit(f"harumi regressed: {', '.join(worse)}")
print("no regression")
PY
