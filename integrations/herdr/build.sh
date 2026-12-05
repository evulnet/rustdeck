#!/bin/sh
# herdr plugin build step (Linux/macOS). herdr's server often runs with a bare
# system PATH, without ~/.cargo/bin where rustup puts cargo, so look there too.
# If something is missing, say exactly what to run on this machine.
set -eu
cargo_home=${CARGO_HOME:-$HOME/.cargo}
cargo=$(command -v cargo 2>/dev/null || true)
if [ -z "$cargo" ] && [ -x "$cargo_home/bin/cargo" ]; then
    cargo="$cargo_home/bin/cargo"
fi
linker=$(command -v cc 2>/dev/null || command -v gcc 2>/dev/null || command -v clang 2>/dev/null || true)

if [ -n "$cargo" ] && [ -n "$linker" ]; then
    # rustup's cargo finds rustc next to it.
    PATH="$(dirname "$cargo"):$PATH"
    export PATH
    echo "rustdeck: building the bridge with $cargo"
    exec "$cargo" build --release --manifest-path ../../Cargo.toml -p rustdeck-herdr
fi

# Something's missing: work out the commands for this system.
linker_cmd=""
if [ -z "$linker" ]; then
    if [ "$(uname -s)" = Darwin ]; then
        linker_cmd="xcode-select --install"
    elif command -v apt-get >/dev/null 2>&1; then
        linker_cmd="sudo apt-get install -y build-essential curl"
    elif command -v dnf >/dev/null 2>&1; then
        linker_cmd="sudo dnf install -y gcc curl"
    elif command -v pacman >/dev/null 2>&1; then
        linker_cmd="sudo pacman -S --needed base-devel curl"
    elif command -v zypper >/dev/null 2>&1; then
        linker_cmd="sudo zypper install -y gcc curl"
    elif command -v apk >/dev/null 2>&1; then
        linker_cmd="sudo apk add build-base curl"
    else
        linker_cmd="(install a C compiler/linker such as gcc with your package manager)"
    fi
fi
rust_cmd=""
if [ -z "$cargo" ]; then
    rust_cmd="curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y"
fi

{
    echo
    echo "rustdeck: this plugin builds a small Rust program, and this machine is missing:"
    [ -z "$cargo" ] && echo "  - Rust (cargo): not on PATH or in $cargo_home/bin"
    [ -z "$linker" ] && echo "  - a C linker (cc): Rust needs it to link"
    echo
    echo "Install with:"
    [ -n "$linker_cmd" ] && echo "  $linker_cmd"
    [ -n "$rust_cmd" ] && echo "  $rust_cmd"
    echo
    echo "then run the install again:"
    echo "  herdr plugin install evulnet/rustdeck/integrations/herdr"
    echo
    echo "(Rust's installer is the official one from rust-lang.org; it installs to ~/.cargo"
    echo " for this user only, and this plugin finds it there.)"
} >&2
exit 1
