# herdr plugin build step (Windows). herdr's server may not have rustup's
# directory on PATH, so look there too.
$ErrorActionPreference = 'Stop'
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
$home_cargo = Join-Path ($(if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' })) 'bin\cargo.exe'
if (-not $cargo -and (Test-Path $home_cargo)) { $cargo = $home_cargo }
if (-not $cargo) {
    $e = [Console]::Error
    $e.WriteLine("")
    $e.WriteLine("rustdeck: this plugin builds a small Rust program, and Rust (cargo) isn't installed")
    $e.WriteLine("(looked on PATH and at $home_cargo).")
    $e.WriteLine("")
    $e.WriteLine("Install with:")
    $e.WriteLine("  winget install --id Rustlang.Rustup -e")
    $e.WriteLine("  winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override ""--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended""")
    $e.WriteLine("(the second is the C++ build tools Rust links with; skip it if Visual Studio is installed)")
    $e.WriteLine("")
    $e.WriteLine("then open a new terminal and run the install again:")
    $e.WriteLine("  herdr plugin install evulnet/rustdeck/integrations/herdr")
    exit 1
}
$env:PATH = (Split-Path $cargo) + ';' + $env:PATH
Write-Output "rustdeck: building the bridge with $cargo"
& $cargo build --release --manifest-path ..\..\Cargo.toml -p rustdeck-herdr
exit $LASTEXITCODE
