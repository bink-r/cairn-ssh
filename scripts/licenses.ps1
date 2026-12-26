# Collects the license texts of everything in Cairn in target\licenses, for the packages.
# Works in Windows PowerShell 5.1 and in pwsh. Needs cargo-about:
#
#   cargo install cargo-about --version 0.9.3 --locked --features cli
#   powershell -ExecutionPolicy Bypass -File scripts\licenses.ps1

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not (Get-Command cargo-about -ErrorAction SilentlyContinue)) {
    Write-Host 'licenses: cargo-about is missing. See the top of scripts/licenses.ps1.' -ForegroundColor Red
    exit 1
}

Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $output = Join-Path 'target' 'licenses'
    if (Test-Path $output) {
        Remove-Item -Recurse -Force $output
    }
    New-Item -ItemType Directory -Force $output | Out-Null

    cargo about generate --locked --fail `
        --manifest-path crates/cairn-app/Cargo.toml `
        --config packaging/licenses/about.toml `
        --output-file "$output/libraries.txt" `
        packaging/licenses/about.hbs
    if ($LASTEXITCODE -ne 0) {
        Write-Host "licenses: cargo about failed (exit code $LASTEXITCODE)" -ForegroundColor Red
        exit $LASTEXITCODE
    }
    Copy-Item LICENSE-MIT "$output/Cairn-MIT.txt"
    Copy-Item LICENSE-APACHE "$output/Cairn-Apache-2.0.txt"
    Copy-Item assets/fonts/*-OFL.txt $output
    # Comes with every Rust toolchain.
    $toolchain = rustc --print sysroot
    Copy-Item (Join-Path $toolchain 'share/doc/rust/COPYRIGHT-library.html') "$output/rust-standard-library.html"
    Write-Host "The license texts are in $output"
}
finally {
    Pop-Location
}
