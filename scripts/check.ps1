# Runs the same checks as CI. Works in Windows PowerShell 5.1 and in pwsh on
# Windows, Linux, and macOS:
#
#   powershell -ExecutionPolicy Bypass -File scripts\check.ps1
#
# -Integration also runs the tests that need Docker: the SSH, known_hosts, saved
# host, file, reconnect, and command tests of cairn-core.
# -Keychain also saves, reads, and deletes a test entry in your own keychain.

param([switch]$Integration, [switch]$Keychain)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-LastExitCode {
    param([string]$Step)

    if ($LASTEXITCODE -ne 0) {
        Write-Host "check failed: $Step (exit code $LASTEXITCODE)" -ForegroundColor Red
        exit $LASTEXITCODE
    }
}

function Test-Docker {
    if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
        return $false
    }
    # Windows PowerShell turns redirected stderr into a terminating error under
    # 'Stop'. The setting is local to this function.
    $ErrorActionPreference = 'Continue'
    docker info 2>&1 | Out-Null
    return $LASTEXITCODE -eq 0
}

# Checked first, so a stopped Docker does not cost a full run of the other checks.
if ($Integration -and -not (Test-Docker)) {
    Write-Host 'check failed: -Integration needs Docker, but `docker info` fails. Is Docker running?' -ForegroundColor Red
    exit 1
}

Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    Write-Host '==> cargo fmt'
    cargo fmt --all --check
    Assert-LastExitCode 'cargo fmt'

    Write-Host '==> cargo clippy'
    cargo clippy --workspace --all-targets --all-features --locked '--' -D warnings
    Assert-LastExitCode 'cargo clippy'

    Write-Host '==> cargo test'
    cargo test --workspace --all-features --locked
    Assert-LastExitCode 'cargo test'

    if ($Keychain) {
        Write-Host '==> cargo test (your keychain)'
        cargo test -p cairn-core --all-features --lib --locked '--' --ignored the_real_keychain
        Assert-LastExitCode 'cargo test (your keychain)'
    }

    if ($Integration) {
        Write-Host '==> cargo test (integration, needs Docker)'
        cargo test -p cairn-core --test ssh --test known_hosts --test saved_hosts --test files --test reconnect --test commands --locked '--' --ignored
        Assert-LastExitCode 'cargo test (integration)'
    }

    Write-Host '==> cairn-core purity'
    $tree = cargo tree -p cairn-core -e normal --all-features --target all --prefix none --locked
    Assert-LastExitCode 'cargo tree'

    $forbidden = @($tree | Where-Object { $_ -match '^(egui\S*|eframe|winit|wgpu|glow) ' })
    if ($forbidden.Count -gt 0) {
        Write-Host 'check failed: cairn-core must not depend on GUI packages:' -ForegroundColor Red
        $forbidden | Sort-Object -Unique | ForEach-Object { Write-Host "  $_" }
        exit 1
    }

    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) {
        Write-Host '==> licenses and sources of the libraries'
        cargo deny --locked check licenses sources
        Assert-LastExitCode 'cargo deny'
    }
    else {
        Write-Host '==> licenses of the libraries: skipped, because cargo-deny is not installed. CI checks them.'
    }

    Write-Host 'All checks passed.' -ForegroundColor Green
}
finally {
    Pop-Location
}
