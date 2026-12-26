# Makes the packages for Windows in target\packages: an installer and a zip.
#
#   powershell -ExecutionPolicy Bypass -File scripts\package.ps1
#
# Needs Inno Setup 6 (winget install JRSoftware.InnoSetup) and cargo-about (see
# scripts\licenses.ps1). With -KeepLicenses it uses the texts that are in target\licenses.

param([switch]$KeepLicenses)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$target = 'x86_64-pc-windows-msvc'

function Stop-WithError {
    param([string]$Message)

    Write-Host "package: $Message" -ForegroundColor Red
    exit 1
}

function Find-InnoSetup {
    $command = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }
    foreach ($folder in ${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA\Programs") {
        $path = Join-Path $folder 'Inno Setup 6\ISCC.exe'
        if (Test-Path $path) {
            return $path
        }
    }
    Stop-WithError 'Inno Setup 6 is missing. Install it with: winget install JRSoftware.InnoSetup'
}

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $compiler = Find-InnoSetup

    if (-not $KeepLicenses) {
        & (Join-Path $PSScriptRoot 'licenses.ps1')
        if ($LASTEXITCODE -ne 0) {
            Stop-WithError 'the license texts are missing'
        }
    }
    if (-not (Test-Path 'target\licenses\libraries.txt')) {
        Stop-WithError 'the license texts are missing'
    }

    # With --target the files are apart from those of `cargo run`, so a Cairn that is
    # running does not get in the way.
    cargo build --release --locked -p cairn-app --target $target
    if ($LASTEXITCODE -ne 0) {
        Stop-WithError 'cargo build failed'
    }
    $program = Join-Path $root "target\$target\release\cairn.exe"

    # A clean Windows does not have these files, and then does not start Cairn.
    $text = [System.Text.Encoding]::GetEncoding(28591).GetString([System.IO.File]::ReadAllBytes($program))
    foreach ($runtime in 'VCRUNTIME', 'MSVCP', 'api-ms-win-crt') {
        if ($text -match "$runtime[\w-]*\.dll") {
            Stop-WithError "cairn.exe needs $($Matches[0]). Is .cargo\config.toml in use?"
        }
    }

    $version = (Get-Item $program).VersionInfo.ProductVersion
    if ($version -notmatch '^\d+\.\d+\.\d+$') {
        Stop-WithError "unexpected version '$version'"
    }

    $packages = Join-Path $root 'target\packages'
    $files = Join-Path $packages 'windows\Cairn'
    if (Test-Path $files) {
        Remove-Item -Recurse -Force $files
    }
    New-Item -ItemType Directory -Force $files | Out-Null
    Copy-Item $program $files
    Copy-Item -Recurse (Join-Path $root 'target\licenses') (Join-Path $files 'licenses')

    $zip = Join-Path $packages "cairn-$version-windows-x64.zip"
    Compress-Archive -Force -Path $files -DestinationPath $zip

    & $compiler /Qp "/DVersion=$version" "/DSource=$files" "/DOutput=$packages" packaging\windows\cairn.iss
    if ($LASTEXITCODE -ne 0) {
        Stop-WithError 'Inno Setup failed'
    }

    Get-ChildItem $packages -File -Filter "cairn-$version-windows-*" | ForEach-Object {
        Write-Host ('{0}  {1:N1} MB' -f $_.FullName, ($_.Length / 1MB)) -ForegroundColor Green
    }
}
finally {
    Pop-Location
}
