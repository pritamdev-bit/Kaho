# Multi-round E2E test: runs several dictations in the SAME app session to catch state-reuse bugs.
param(
    [string]$Wav = "crates\bench\recordings\my_test.wav",
    [string]$Expected = "Kal morning das baje meeting hai.",
    [int]$Rounds = 3,
    [int]$StartupWaitSeconds = 14,
    [switch]$UseMic
)

if ($UseMic -and -not $PSBoundParameters.ContainsKey("Expected")) { $Expected = "" }

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe" }
$wavPath = (Resolve-Path $Wav).Path
$targetScript = Join-Path $PSScriptRoot "e2e-target.ps1"
$outFile = Join-Path $env:TEMP "hinglish-e2e-multi-target.txt"
Remove-Item $outFile -ErrorAction SilentlyContinue

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class NativeInput {
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint uCode, uint uMapType);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_SPACE = 0x20, VK_A = 0x41, VK_DELETE = 0x2E, VK_RCONTROL = 0xA3;
    public const uint KEYUP = 0x0002;
    public static void Down(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), 0, UIntPtr.Zero); }
    public static void Up(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), KEYUP, UIntPtr.Zero); }
    public static void Combo(byte mod, byte key) {
        Down(mod); Thread.Sleep(40); Down(key); Thread.Sleep(60); Up(key); Thread.Sleep(40); Up(mod);
    }
    public static bool ForceForeground(IntPtr hwnd) {
        ShowWindow(hwnd, 9);
        uint fgPid;
        uint fgThread = GetWindowThreadProcessId(GetForegroundWindow(), out fgPid);
        uint curThread = GetCurrentThreadId();
        AttachThreadInput(curThread, fgThread, true);
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
        AttachThreadInput(curThread, fgThread, false);
        Thread.Sleep(250);
        return GetForegroundWindow() == hwnd;
    }
}
"@

$app = $null
$target = $null
function Stop-TestProcesses {
    if ($app) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    if ($target) { Stop-Process -Id $target.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item Env:HINGLISH_TEST_WAV -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_DEBUG_LOG -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_TARGET_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_SETTINGS -ErrorAction SilentlyContinue
}

try {
    $pwsh = (Get-Process -Id $PID).Path
    $target = Start-Process -FilePath $pwsh -ArgumentList "-NoProfile", "-STA", "-File", "`"$targetScript`"", "-OutFile", "`"$outFile`"" -PassThru
    $targetHwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 40 -and $targetHwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 250
        $target.Refresh()
        if ($target.MainWindowHandle -ne 0) { $targetHwnd = $target.MainWindowHandle }
    }
    if ($targetHwnd -eq [IntPtr]::Zero) { throw "Could not find the E2E target window" }

    $debugLog = Join-Path $env:TEMP "hinglish-e2e-multi-debug.log"
    Remove-Item $debugLog -ErrorAction SilentlyContinue
    if ($UseMic) {
        Remove-Item Env:HINGLISH_TEST_WAV -ErrorAction SilentlyContinue
    } else {
        $env:HINGLISH_TEST_WAV = $wavPath
    }
    $env:HINGLISH_DEBUG_LOG = $debugLog
    $env:HINGLISH_TEST_TARGET_EXE = "pwsh.exe"
    $testSettings = Join-Path $env:TEMP "hinglish-e2e-settings.json"
    Remove-Item $testSettings -ErrorAction SilentlyContinue
    $env:HINGLISH_TEST_SETTINGS = $testSettings
    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
    Start-Sleep -Seconds $StartupWaitSeconds

    $failures = 0
    for ($round = 1; $round -le $Rounds; $round++) {
        if (-not [NativeInput]::ForceForeground($targetHwnd)) { throw "Could not focus target in round $round" }
        [NativeInput]::Combo([NativeInput]::VK_CONTROL, [NativeInput]::VK_A)
        Start-Sleep -Milliseconds 150
        [NativeInput]::Down([NativeInput]::VK_DELETE); [NativeInput]::Up([NativeInput]::VK_DELETE)
        Start-Sleep -Milliseconds 300

        $holdMs = if ($UseMic) { 2000 } else { 1200 }
        # Default PTT binding is the single Right Ctrl key.
        [NativeInput]::Down([NativeInput]::VK_RCONTROL)
        Start-Sleep -Milliseconds $holdMs
        [NativeInput]::Up([NativeInput]::VK_RCONTROL)
        Start-Sleep -Seconds 4

        $actual = ""
        if (Test-Path $outFile) { $actual = (Get-Content $outFile -Raw) }
        if ($null -eq $actual) { $actual = "" }
        $actual = $actual.Trim()
        $ok = ($actual -eq $Expected)
        if (-not $ok) { $failures++ }
        Write-Host "Round $round : $(if ($ok) { 'PASS' } else { 'FAIL' }) | actual='$actual'"
    }
    Write-Host "--- app debug log ---"
    if (Test-Path $debugLog) { Get-Content $debugLog | Select-Object -Last 40 } else { Write-Host "(no debug log)" }
    if ($failures -eq 0) { Write-Host "ALL PASS"; exit 0 }
    Write-Host "$failures/$Rounds FAILED"
    exit 1
}
finally {
    Stop-TestProcesses
}
