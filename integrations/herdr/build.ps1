# herdr plugin build step (Windows). herdr's server may not have rustup's
# directory on PATH, so look there too.
$ErrorActionPreference = 'Stop'
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
$home_cargo = Join-Path ($(if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' })) 'bin\cargo.exe'
if (-not $cargo -and (Test-Path $home_cargo)) { $cargo = $home_cargo }
if (-not $cargo) {
    [Console]::Error.WriteLine("rustdeck: cargo not found (looked on PATH and at $home_cargo).")
    [Console]::Error.WriteLine("Install Rust (https://rustup.rs, with the MSVC build tools), then reinstall the plugin.")
    exit 1
}
$env:PATH = (Split-Path $cargo) + ';' + $env:PATH
Write-Output "rustdeck: building the bridge with $cargo"
& $cargo build --release --manifest-path ..\..\Cargo.toml -p rustdeck-herdr
exit $LASTEXITCODE
