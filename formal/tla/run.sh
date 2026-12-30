#!/usr/bin/env bash
# Model-checks every spec in this directory with TLC.
# The fixed model must pass; the model of the old code must be refuted.
# Usage: TLA2TOOLS=/path/to/tla2tools.jar ./run.sh
set -euo pipefail
cd "$(dirname "$0")"
jar="${TLA2TOOLS:?set TLA2TOOLS to tla2tools.jar}"
meta="$(mktemp -d)"
trap 'rm -rf "$meta"' EXIT

tlc() {
  java -XX:+UseParallelGC -cp "$jar" tlc2.TLC -nowarning -metadir "$meta/$2" -config "$2" "$1"
}

for spec in *.tla; do
  name="${spec%.tla}"
  echo "== $name"
  tlc "$spec" "$name.cfg"
  echo "== $name before the fix (a violation is expected)"
  status=0
  tlc "$spec" "$name.before-fix.cfg" >"$meta/out" 2>&1 || status=$?
  # TLC exits 12 for an invariant violation and 13 for a temporal property.
  if [[ $status -ne 12 && $status -ne 13 ]]; then
    cat "$meta/out"
    echo "expected a violation, TLC exited with $status" >&2
    exit 1
  fi
  grep -E '^Error:' "$meta/out" | head -2
done
