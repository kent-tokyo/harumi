# Formal models

| Directory | Tool | What it covers |
| --- | --- | --- |
| `tla/` | TLA+ (TLC) | Incremental object reading, the shared render cache, the release workflow |
| `lean/` | Lean 4 (no Mathlib) | Range merging, chunk rounding, affine transforms |

Each TLA+ spec has two configurations: the current behaviour, which TLC must
accept, and the behaviour before the fix it led to, which TLC must refute.

The Lean files print input/output tables (`lean/vectors/`) that `cargo test`
replays against the Rust functions, so the code cannot drift from the models
unnoticed. The proofs are about exact integers: overflow and `f32` rounding are
outside their scope.

```sh
TLA2TOOLS=/path/to/tla2tools.jar formal/tla/run.sh
formal/lean/run.sh          # check proofs and rewrite the tables
formal/lean/run.sh --check  # check proofs and compare the tables
```

`formal/` is excluded from the crate published to crates.io.
