#!/usr/bin/env bash
# Render the vector fixtures with harumi's `render` feature and with Poppler,
# and fail when the mean per-channel difference exceeds the limit.
set -euo pipefail

output_dir="${1:-/tmp/harumi-render-fixture}"
limit="${2:-8}"

if ! command -v pdftoppm >/dev/null 2>&1; then
    printf 'pdftoppm is required\n' >&2
    exit 127
fi

mkdir -p "$output_dir"
cargo build --quiet --features render --example render_fixtures --example render_page
target_dir="${CARGO_TARGET_DIR:-target}"
"$target_dir/debug/examples/render_fixtures" "$output_dir" tests/fixtures/NotoSansJP-Regular.ttf >/dev/null

status=0
report="$output_dir/report.jsonl"
: >"$report"
for pdf in "$output_dir"/*.pdf; do
    name="$(basename "$pdf" .pdf)"
    pdftoppm -r 72 -singlefile "$pdf" "$output_dir/$name-poppler"
    if ! "$target_dir/debug/examples/render_page" "$pdf" 1 72 "$output_dir/$name-harumi.ppm" \
        "$output_dir/$name-poppler.ppm" "$limit" >>"$report"; then
        printf 'render difference over limit: %s\n' "$name" >&2
        status=1
    fi
done
cat "$report"
exit "$status"
