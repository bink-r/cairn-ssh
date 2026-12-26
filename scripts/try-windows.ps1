# Installs Cairn, starts it, takes a picture of its window, installs it again while it is
# open, and removes it:
#
#   powershell -ExecutionPolicy Bypass -File scripts\try-windows.ps1 -Packages target\packages -Picture cairn.png
#
# Needs Windows PowerShell 5.1. It stops if Cairn is installed already, because it would remove that one.

param(
    [Parameter(Mandatory)][string]$Packages,
    [Parameter(Mandatory)][string]$Picture
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Stop-WithError {
    param([string]$Message)

    Write-Host "try: $Message" -ForegroundColor Red
    exit 1
}

function Get-Installed {
    Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Cairn' }
}

function Invoke-Setup {
    param([string]$File)

    $setup = Start-Process $File '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -PassThru
    # Reading it now keeps the exit code available.
    $null = $setup.Handle
    if (-not $setup.WaitForExit(120000)) {
        $setup.Kill()
        Stop-WithError "$File does not end"
    }
    if ($setup.ExitCode -ne 0) {
        Stop-WithError "$File failed (exit code $($setup.ExitCode))"
    }
}

Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Text;

public static class Windows {
    [DllImport("user32")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    delegate bool Visit(IntPtr window, IntPtr data);
    struct Edges { public int Left, Top, Right, Bottom; }
    [DllImport("user32")] static extern bool EnumWindows(Visit visit, IntPtr data);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
    [DllImport("user32")] static extern bool GetWindowRect(IntPtr window, out Edges edges);
    [DllImport("user32")] static extern bool PrintWindow(IntPtr window, IntPtr target, uint flags);

    static string Title(IntPtr window) {
        var text = new StringBuilder(200);
        GetWindowText(window, text, text.Capacity);
        return text.ToString();
    }

    static IntPtr Find(int process) {
        var found = IntPtr.Zero;
        EnumWindows((window, data) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner == process && IsWindowVisible(window) && Title(window).StartsWith("Cairn")) {
                found = window;
            }
            return found == IntPtr.Zero;
        }, IntPtr.Zero);
        return found;
    }

    public static string TitleOf(int process) {
        var window = Find(process);
        return window == IntPtr.Zero ? "" : Title(window);
    }

    public static void Save(int process, string file) {
        var window = Find(process);
        Edges edges;
        GetWindowRect(window, out edges);
        using (var picture = new Bitmap(edges.Right - edges.Left, edges.Bottom - edges.Top)) {
            using (var graphics = Graphics.FromImage(picture)) {
                var target = graphics.GetHdc();
                // 2 also draws what the graphics card makes.
                PrintWindow(window, target, 2);
                graphics.ReleaseHdc(target);
            }
            picture.Save(file, System.Drawing.Imaging.ImageFormat.Png);
        }
    }
}
'@

# Real pixels (per monitor, version 2), or the picture misses a part.
[void][Windows]::SetProcessDpiAwarenessContext([IntPtr](-4))

if (Get-Installed) {
    Stop-WithError 'Cairn is installed already, and this would remove it'
}
$setups = @(Get-ChildItem $Packages -Filter 'cairn-*-windows-x64-setup.exe')
$zips = @(Get-ChildItem $Packages -Filter 'cairn-*-windows-x64.zip')
if ($setups.Count -ne 1 -or $zips.Count -ne 1) {
    Stop-WithError "expected one installer and one zip in $Packages"
}
$setup = $setups[0].FullName
$picturePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Picture)

$work = Join-Path ([System.IO.Path]::GetTempPath()) "cairn-try-$PID"
New-Item -ItemType Directory $work | Out-Null
$env:CAIRN_CONFIG_DIR = Join-Path $work 'config'
New-Item -ItemType Directory $env:CAIRN_CONFIG_DIR | Out-Null
$settings = Join-Path $env:CAIRN_CONFIG_DIR 'settings.toml'
[System.IO.File]::WriteAllText($settings, "schema = 1`ntheme = `"light`"`n")

$cairn = $null
try {
    Invoke-Setup $setup
    $installed = Get-Installed
    if (-not $installed) {
        Stop-WithError 'Windows does not know that Cairn is installed'
    }
    $program = Join-Path $installed.InstallLocation 'cairn.exe'

    Expand-Archive $zips[0].FullName $work
    if ((Get-FileHash $program).Hash -ne (Get-FileHash (Join-Path $work 'Cairn\cairn.exe')).Hash) {
        Stop-WithError 'the zip has another program'
    }

    $cairn = Start-Process $program -PassThru
    $title = ''
    for ($i = 0; $i -lt 60 -and -not $title; $i++) {
        Start-Sleep -Milliseconds 500
        $title = [Windows]::TitleOf($cairn.Id)
    }
    if (-not $title) {
        Stop-WithError 'Cairn shows no window'
    }
    # For the first frames.
    Start-Sleep 2
    [Windows]::Save($cairn.Id, $picturePath)

    if ($title -eq 'Cairn') {
        Write-Host 'The window opened.'
        # The installer closes it.
        Invoke-Setup $setup
        if (-not $cairn.WaitForExit(10000)) {
            Stop-WithError 'Cairn is still open after an update'
        }
    }
    elseif ($title -eq 'Cairn cannot start') {
        # A machine without a graphics card may have no OpenGL.
        Write-Host 'No window here, and Cairn says so.'
        $cairn.Kill()
        $cairn.WaitForExit()
    }
    else {
        Stop-WithError "unexpected window '$title'"
    }

    Invoke-Setup $installed.UninstallString.Trim('"')
    # A copy of the uninstaller does the last part.
    for ($i = 0; $i -lt 40 -and (Test-Path $program); $i++) {
        Start-Sleep -Milliseconds 250
    }
    if ((Test-Path $program) -or (Get-Installed)) {
        Stop-WithError 'Cairn is still there after removing it'
    }
    if (-not (Test-Path $settings)) {
        Stop-WithError 'the settings are gone after removing Cairn'
    }
    Write-Host 'Installed, started, and removed.' -ForegroundColor Green
}
finally {
    if ($cairn -and -not $cairn.HasExited) {
        $cairn.Kill()
        $cairn.WaitForExit()
    }
    Remove-Item -Recurse -Force $work
}
