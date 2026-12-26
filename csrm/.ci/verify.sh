#!/usr/bin/env bash
set -euo pipefail
exec 2>&1
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-always}"

# Retain the exact committed graph used by all locked checks.
cp Cargo.lock "${ARTIFACT_ROOT:?}/Cargo.lock"

python3 .github/check-first-party.py
rustc --version
cargo fmt --all --check
cargo metadata --locked --format-version 1 > dependency-metadata.json
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
