#!/usr/bin/env bash
# The repo's checks. Exit 0 only when the branch is fit to review.
#
# The gate runs this script from the main checkout with the job's worktree as
# the working directory. Keep it fast, deterministic and non-interactive: no
# watch modes, no prompts, nothing that rewrites files.
set -euo pipefail

echo "Running cargo fmt --check..."
cargo fmt --check

echo "Running cargo build --workspace..."
cargo build --workspace

echo "Running cargo test --workspace..."
cargo test --workspace

echo "Running cargo clippy --workspace..."
cargo clippy --workspace

echo "All checks passed."
