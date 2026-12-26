# Runs the OpenSSH test server for trying the client by hand. It listens on
# 127.0.0.1 only and gets a new password and host key on every start:
#
#   powershell -ExecutionPolicy Bypass -File scripts\dev-sshd.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\dev-sshd.ps1 -Port 2200
#   powershell -ExecutionPolicy Bypass -File scripts\dev-sshd.ps1 -PublicKey path\to\key.pub
#   powershell -ExecutionPolicy Bypass -File scripts\dev-sshd.ps1 -Stop

param(
    [ValidateRange(1, 65535)]
    [int]$Port = 2222,
    [string]$PublicKey,
    [switch]$Stop
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$container = 'cairn-dev-sshd'
$image = 'cairn-dev-sshd:latest'

function Stop-WithError {
    param([string]$Message)

    Write-Host "dev-sshd: $Message" -ForegroundColor Red
    exit 1
}

# Returns stdout and stderr of docker as lines. Windows PowerShell turns
# redirected stderr into a terminating error under 'Stop', which is relaxed
# inside this function only.
function Get-DockerOutput {
    param([string[]]$Arguments)

    $ErrorActionPreference = 'Continue'
    & docker @Arguments 2>&1 | ForEach-Object { "$_" }
}

function Remove-DevContainer {
    $found = docker ps --all --quiet --filter "name=^/$container`$"
    if ($LASTEXITCODE -ne 0) { Stop-WithError 'docker ps failed.' }
    if (-not $found) { return $false }

    docker rm --force $container | Out-Null
    if ($LASTEXITCODE -ne 0) { Stop-WithError "could not remove $container." }
    return $true
}

if (-not (Get-Command docker -ErrorAction SilentlyContinue)) {
    Stop-WithError 'docker is not installed or not on PATH.'
}
Get-DockerOutput 'info' | Out-Null
if ($LASTEXITCODE -ne 0) { Stop-WithError '`docker info` fails. Is Docker running?' }

if ($Stop) {
    if (Remove-DevContainer) {
        Write-Host "Removed $container."
    }
    else {
        Write-Host "$container does not exist."
    }
    exit 0
}

$authorizedKeys = ''
if ($PublicKey) {
    if (-not (Test-Path -LiteralPath $PublicKey -PathType Leaf)) {
        Stop-WithError "public key not found: $PublicKey"
    }
    $authorizedKeys = (Get-Content -LiteralPath $PublicKey -Raw).Trim()
    # Guards against passing the private key file by mistake.
    if ($authorizedKeys -notmatch '^(ssh-|ecdsa-|sk-)') {
        Stop-WithError "not an OpenSSH public key: $PublicKey"
    }
}

$context = Join-Path (Split-Path -Parent $PSScriptRoot) 'crates/cairn-core/tests/sshd'
docker build --tag $image $context
if ($LASTEXITCODE -ne 0) { Stop-WithError 'docker build failed.' }

$alphabet = 'abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789'
$bytes = New-Object byte[] 20
$random = [System.Security.Cryptography.RandomNumberGenerator]::Create()
$random.GetBytes($bytes)
$random.Dispose()
$password = -join ($bytes | ForEach-Object { $alphabet[$_ % $alphabet.Length] })

Remove-DevContainer | Out-Null

# Passed through the environment, so the password is not on a command line.
$env:CAIRN_TEST_PASSWORD = $password
$env:CAIRN_TEST_AUTHORIZED_KEYS = $authorizedKeys
try {
    docker run --detach --name $container --publish "127.0.0.1:${Port}:22" `
        --env CAIRN_TEST_PASSWORD --env CAIRN_TEST_AUTHORIZED_KEYS $image | Out-Null
    $runExitCode = $LASTEXITCODE
}
finally {
    Remove-Item Env:CAIRN_TEST_PASSWORD, Env:CAIRN_TEST_AUTHORIZED_KEYS -ErrorAction SilentlyContinue
}
if ($runExitCode -ne 0) {
    # A container that could not start, for example on a busy port, is left behind.
    Remove-DevContainer | Out-Null
    Stop-WithError 'docker run failed.'
}

$deadline = (Get-Date).AddSeconds(30)
do {
    Start-Sleep -Milliseconds 200
    $log = @(Get-DockerOutput 'logs', $container)
    $listening = @($log -match 'Server listening on').Count -gt 0
} until ($listening -or (Get-Date) -gt $deadline)

if (-not $listening) {
    $log | ForEach-Object { Write-Host $_ }
    Remove-DevContainer | Out-Null
    Stop-WithError 'sshd did not start within 30 seconds.'
}

$hostKey = @($log -match '^host-key ')[0] -replace '^host-key ', ''
$onWindows = [System.Environment]::OSVersion.Platform -eq 'Win32NT'
$nullFile = if ($onWindows) { 'NUL' } else { '/dev/null' }

# The host key changes on every start, so the command below leaves your
# known_hosts and ssh config alone.
Write-Host ''
Write-Host "SSH server $container is running on 127.0.0.1:$Port" -ForegroundColor Green
Write-Host "  user:      cairn"
Write-Host "  password:  $password"
Write-Host "  host key:  $hostKey"
Write-Host "  connect:   ssh -F $nullFile -o UserKnownHostsFile=$nullFile -p $Port cairn@127.0.0.1"
if ($PublicKey) {
    Write-Host '             add -i <private key> to log in with your key'
}
Write-Host "  log:       docker logs $container"
Write-Host "  stop:      scripts\dev-sshd.ps1 -Stop"
