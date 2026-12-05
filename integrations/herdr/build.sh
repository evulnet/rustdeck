#!/bin/sh
# herdr plugin build step (Linux/macOS). herdr's server often runs with a bare
# system PATH, without ~/.cargo/bin where rustup puts cargo, so look there too.
set -eu
cargo=$(command -v cargo 2>/dev/null || true)
if [ -z "$cargo" ] && [ -x "${CARGO_HOME:-$HOME/.cargo}/bin/cargo" ]; then
    cargo="${CARGO_HOME:-$HOME/.cargo}/bin/cargo"
fi
if [ -z "$cargo" ]; then
    echo "rustdeck: cargo not found (looked on PATH and in ${CARGO_HOME:-$HOME/.cargo}/bin)." >&2
    echo "Install Rust (https://rustup.rs) and a C linker (e.g. build-essential), then reinstall the plugin." >&2
    exit 1
fi
# rustup's cargo finds rustc next to it.
PATH="$(dirname "$cargo"):$PATH"
export PATH
echo "rustdeck: building the bridge with $cargo"
exec "$cargo" build --release --manifest-path ../../Cargo.toml -p rustdeck-herdr
