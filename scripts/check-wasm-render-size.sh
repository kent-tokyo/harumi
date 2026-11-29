#!/usr/bin/env bash
# How much does the `render` feature add to a WASM application?
#
# Builds tools/wasm-render-size without and with `render` (release, LTO,
# opt-level z), optimises both with `wasm-opt -Oz` when it is on PATH,
# gzips them and fails when the gzipped increase exceeds the budget
# (1 MiB by default, issue #146).
set -euo pipefail

budget="${HARUMI_WASM_RENDER_BUDGET:-1048576}"
crate=tools/wasm-render-size
out="${HARUMI_WASM_SIZE_DIR:-target/wasm-render-size}"
mkdir -p "$out"

build() {
    local name=$1
    shift
    cargo build --quiet --release --target wasm32-unknown-unknown \
        --manifest-path "$crate/Cargo.toml" "$@"
    cp "$crate/target/wasm32-unknown-unknown/release/harumi_wasm_render_size.wasm" "$out/$name.wasm"
    if command -v wasm-opt >/dev/null; then
        wasm-opt -Oz --all-features "$out/$name.wasm" -o "$out/$name.opt.wasm"
    else
        echo "wasm-opt not found; measuring the unoptimised build" >&2
        cp "$out/$name.wasm" "$out/$name.opt.wasm"
    fi
    gzip -9 -c "$out/$name.opt.wasm" >"$out/$name.opt.wasm.gz"
}

build base
build render --features render

size() { wc -c <"$1" | tr -d ' '; }
base_raw=$(size "$out/base.opt.wasm")
render_raw=$(size "$out/render.opt.wasm")
base_gz=$(size "$out/base.opt.wasm.gz")
render_gz=$(size "$out/render.opt.wasm.gz")
delta_gz=$((render_gz - base_gz))

report=$(printf '{"base_bytes":%s,"render_bytes":%s,"base_gzip":%s,"render_gzip":%s,"render_gzip_increase":%s,"budget":%s,"wasm_opt":%s}' \
    "$base_raw" "$render_raw" "$base_gz" "$render_gz" "$delta_gz" "$budget" \
    "$(command -v wasm-opt >/dev/null && echo true || echo false)")
echo "$report"
echo "$report" >"$out/report.json"

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
        echo "### WASM size of the \`render\` feature"
        echo
        echo "| build | wasm-opt -Oz | gzip -9 |"
        echo "|---|---:|---:|"
        echo "| without render | $base_raw | $base_gz |"
        echo "| with render | $render_raw | $render_gz |"
        echo "| **increase** | $((render_raw - base_raw)) | **$delta_gz** (budget $budget) |"
    } >>"$GITHUB_STEP_SUMMARY"
fi

if [ "$delta_gz" -gt "$budget" ]; then
    echo "render adds $delta_gz gzipped bytes to WASM, over the $budget budget" >&2
    exit 1
fi
