#!/usr/bin/env bash
# The repo's checks. Exit 0 only when the branch is fit to review.
#
# The gate runs this script from the main checkout with the job's worktree as
# the working directory. Keep it fast, deterministic and non-interactive: no
# watch modes, no prompts, nothing that rewrites files.
#
# Customized for AI Native Airline Inventory (Rust workspace):
#   cargo build --workspace
#   cargo test --workspace
set -euo pipefail

echo "Running cargo build --workspace..."
cargo build --workspace

echo "Running cargo test --workspace..."
cargo test --workspace

echo "All checks passed."
