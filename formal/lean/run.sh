#!/usr/bin/env bash
# Checks the Lean proofs and regenerates the cases in vectors/.
# Fails on an unfinished proof (sorry), on any axiom beyond Lean's standard
# three, and, with --check, when the committed cases are out of date.
set -euo pipefail
cd "$(dirname "$0")"
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT

for file in Ranges Chunks Matrix; do
  echo "== $file"
  lean -DwarningAsError=true "$file.lean" | tee "$out/$file.axioms"
  if grep -oE '\[[^]]*\]' "$out/$file.axioms" | tr -d '[] ' | tr ',' '\n' |
    grep -vxE 'propext|Classical\.choice|Quot\.sound'; then
    echo "$file.lean depends on a non-standard axiom" >&2
    exit 1
  fi
  lean --run "$file.lean" | grep -v ' axioms' >"$out/$file.txt"
done

for file in Ranges Chunks Matrix; do
  target="vectors/$(echo "$file" | tr '[:upper:]' '[:lower:]').txt"
  if [[ "${1:-}" == "--check" ]]; then
    diff -u "$target" "$out/$file.txt"
  else
    cp "$out/$file.txt" "$target"
  fi
done
