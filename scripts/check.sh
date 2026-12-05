#!/usr/bin/env bash
# Lo mismo que corre CI, en local.
set -euo pipefail
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
