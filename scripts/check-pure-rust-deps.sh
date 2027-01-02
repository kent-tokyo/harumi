#!/usr/bin/env bash
set -euo pipefail

# Rejects crates that compile or link C, C++ or assembly files.
#
# The published crates are checked for every target and every feature except
# harumi-ai's `openai` and `anthropic`, whose default TLS backend is ring; their
# `-no-provider` variants are checked instead. Development dependencies are
# checked for the host. This is a dependency-name check, not a proof that no
# build script calls a native tool.
harumi_ai_features="render-full,ocr-backend,openai-no-provider,anthropic-no-provider"

# Bindings that only declare system APIs or JavaScript, without native sources.
allowed_sys='^(js-sys|web-sys|windows-sys|core-foundation-sys) '
native='^(cc|cmake|nasm-rs|pkg-config|vcpkg|bindgen|ring|[a-z0-9_-]+-sys) '

check() {
    local label="$1" tree found
    shift
    tree="$(cargo tree --prefix none --format '{p}' "$@")"
    found="$(grep -E "$native" <<<"$tree" | grep -Ev "$allowed_sys" | sort -u || true)"
    if [[ -n "$found" ]]; then
        printf 'native code in the %s dependencies:\n%s\n' "$label" "$found" >&2
        exit 1
    fi
}

check harumi -p harumi --all-features --target all -e normal,build
check harumi-mcp -p harumi-mcp --all-features --target all -e normal,build
check harumi-ai -p harumi-ai --features "$harumi_ai_features" --target all -e normal,build
check development -p harumi --all-features -e normal,build,dev
check "harumi-ai development" -p harumi-ai --features "$harumi_ai_features" -e normal,build,dev

echo "Pure Rust dependency boundary passed"
