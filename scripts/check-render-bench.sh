#!/usr/bin/env bash
# Render benchmark regression check (issue #146).
#
# Runs the criterion benchmarks in benches/render.rs on the base commit and
# on HEAD (short measurement) and fails when any benchmark's median time grew
# by more than HARUMI_BENCH_MAX_REGRESSION (default 0.35 = 35%; shared CI runners are noisy). Skips when
# neither the renderer nor the benchmarks changed, or when the base has no
# render benchmark yet (then HEAD's numbers are only reported).
#
# Usage: scripts/check-render-bench.sh [<base-rev>]   (default HEAD^1, the
# base branch tip of a GitHub pull_request merge commit)
set -euo pipefail

base="${1:-HEAD^1}"
max="${HARUMI_BENCH_MAX_REGRESSION:-0.35}"
target_dir="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_DIR="$target_dir"
quick=(--warm-up-time 1 --measurement-time 3 --noplot)
group=render_a5_1080p

if ! git rev-parse --verify --quiet "$base^{commit}" >/dev/null; then
    echo "base revision $base not available; skipping benchmark comparison" >&2
    exit 0
fi
if [ -z "${HARUMI_BENCH_FORCE:-}" ] && git diff --quiet "$base" HEAD -- src/render benches Cargo.toml; then
    echo "renderer and benchmarks unchanged since $base; skipping"
    exit 0
fi

rm -rf "$target_dir/criterion/$group"
compare=()
worktree="$target_dir/bench-base"
if git cat-file -e "$base:benches/render.rs" 2>/dev/null; then
    git worktree remove --force "$worktree" 2>/dev/null || true
    git worktree add --detach "$worktree" "$base" >/dev/null
    (cd "$worktree" && cargo bench --quiet --features render --bench render -- \
        "${quick[@]}" --save-baseline pr-base >/dev/null)
    git worktree remove --force "$worktree"
    compare=(--baseline pr-base)
else
    echo "base has no render benchmark; reporting HEAD only"
fi

cargo bench --quiet --features render --bench render -- "${quick[@]}" "${compare[@]}" >/dev/null || true

python3 - "$target_dir/criterion/$group" "$max" <<'PY'
import json, os, sys
root, limit = sys.argv[1], float(sys.argv[2])
rows, worst = [], []
for name in sorted(os.listdir(root)):
    d = os.path.join(root, name)
    new = os.path.join(d, "new", "estimates.json")
    if not os.path.exists(new):
        continue
    mean_ms = json.load(open(new))["median"]["point_estimate"] / 1e6
    change = None
    cf = os.path.join(d, "change", "estimates.json")
    if os.path.exists(cf):
        change = json.load(open(cf))["median"]["point_estimate"]
        if change > limit:
            worst.append(f"{name}: +{change:.0%}")
    rows.append((name, mean_ms, change))
lines = ["### Render benchmarks (A5 page fitted to 1080 px)", "",
         "| benchmark | median | change vs base |", "|---|---:|---:|"]
for n, ms, ch in rows:
    lines.append(f"| {n} | {ms:.1f} ms | {'' if ch is None else f'{ch:+.1%}'} |")
text = "\n".join(lines)
print(text)
summary = os.environ.get("GITHUB_STEP_SUMMARY")
if summary:
    open(summary, "a").write(text + "\n")
if not rows:
    sys.exit("no benchmark results found")
if worst:
    sys.exit(f"render benchmarks regressed by more than {limit:.0%}: " + ", ".join(worst))
PY
