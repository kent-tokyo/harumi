#!/usr/bin/env bash
# Packs a built harumi-mcp binary into an MCP Bundle (.mcpb) and checks that the
# binary inside answers an MCP client.
#
#   harumi-mcp/mcpb/pack.sh <binary> <darwin|win32|linux> <output.mcpb>
set -euo pipefail

binary="$1" platform="$2" output="$3"
root="$(cd "$(dirname "$0")/../.." && pwd)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

version="$(cargo metadata --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" |
  jq -r '.packages[] | select(.name == "harumi-mcp") | .version' | tr -d '\r')"
exe=""
if [ "$platform" = win32 ]; then exe=".exe"; fi

mkdir -p "$stage/server" "$stage/work"
cp "$binary" "$stage/server/harumi-mcp$exe"
chmod +x "$stage/server/harumi-mcp$exe"
jq --arg version "$version" --arg platform "$platform" --arg exe "$exe" '
  .version = $version
  | .compatibility.platforms = [$platform]
  | .server.entry_point += $exe
  | .server.mcp_config.command += $exe
' "$root/harumi-mcp/mcpb/manifest.json" > "$stage/manifest.json"
cp "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$root/harumi-mcp/README.md" "$stage/"

reply="$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' |
  "$stage/server/harumi-mcp$exe" --root "$stage/work")"
grep -q "\"version\":\"$version\"" <<<"$reply"
grep -q '"pdf_to_markdown"' <<<"$reply"
rmdir "$stage/work"

npx --yes @anthropic-ai/mcpb@2.1.2 validate "$stage/manifest.json"
npx --yes @anthropic-ai/mcpb@2.1.2 pack "$stage" "$output"
