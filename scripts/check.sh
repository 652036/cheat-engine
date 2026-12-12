#!/bin/sh
# Run from any directory with Rust, rustfmt, Clippy and a native C toolchain.
set -eu
cd "$(dirname "$0")/.."

case "${1-}" in
    "") ;;
    --msrv)
        # The minimum stable toolchain must be installed with rustup.
        cargo +1.89.0 check --locked --workspace --all-targets
        ;;
    *) printf 'Usage: %s [--msrv]\n' "$0" >&2; exit 2 ;;
esac

cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
cargo test --locked --workspace --doc
RUSTDOCFLAGS="${RUSTDOCFLAGS-} -D warnings" cargo doc --locked --workspace --no-deps
