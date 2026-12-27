# Automated E2E test for undo last dictation (Ctrl+Alt+Z).
#
# 1. Dictate into target A, verify the text.
# 2. Press Ctrl+Alt+Z in target A, verify the text is removed.
# 3. Dictate into target A again, focus target B, press Ctrl+Alt+Z, verify target A is untouched
#    (undo must refuse when focus moved to another window).
#
# Usage: .\scripts\e2e-undo.ps1

param(
    [string]$Wav = "crates\bench\recordings\my_test.wav",
    [string]$Expected = "kal morning das baje meeting hai.",
    [int]$StartupWaitSeconds = 14,
    [string]$UndoChord = "Ctrl+Alt+Z",
    [string]$SettingsJson = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe (run scripts\build-app.ps1)" }
$wavPath = (Resolve-Path $Wav).Path
$targetScript = Join-Path $PSScriptRoot "e2e-target.ps1"
$outA = Join-Path $env:TEMP "hinglish-e2e-undo-a.txt"
$outB = Join-Path $env:TEMP "hinglish-e2e-undo-b.txt"
Remove-Item $outA, $outB -ErrorAction SilentlyContinue

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class UndoInput {
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint uCode, uint uMapType);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_Z = 0x5A, VK_RCONTROL = 0xA3;
    public const uint KEYUP = 0x0002;
    public static void Down(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), 0, UIntPtr.Zero); }
    public static void Up(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), KEYUP, UIntPtr.Zero); }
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
    public static void Chord(byte mod1, byte mod2, byte key) {
        Down(mod1); Thread.Sleep(40);
        Down(mod2); Thread.Sleep(40);
        Down(key); Thread.Sleep(60);
        Up(key); Thread.Sleep(40);
        Up(mod2); Thread.Sleep(40);
        Up(mod1);
    }
}
"@

$app = $null
$targetA = $null
$targetB = $null

function Stop-TestProcesses {
    if ($app) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    if ($targetA) { Stop-Process -Id $targetA.Id -Force -ErrorAction SilentlyContinue }
    if ($targetB) { Stop-Process -Id $targetB.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item Env:HINGLISH_TEST_WAV -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_DEBUG_LOG -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_TARGET_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_SETTINGS -ErrorAction SilentlyContinue
    Remove-Item $outA, $outB -ErrorAction SilentlyContinue
}

function Start-Target([string]$outFile) {
    $pwsh = (Get-Process -Id $PID).Path
    $p = Start-Process -FilePath $pwsh -ArgumentList "-NoProfile", "-STA", "-File", "`"$targetScript`"", "-OutFile", "`"$outFile`"" -PassThru
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 250
        $p.Refresh()
        if ($p.MainWindowHandle -ne 0) { return @{ Proc = $p; Hwnd = $p.MainWindowHandle } }
    }
    throw "Could not find a target window"
}

function Read-Target([string]$outFile) {
    if (-not (Test-Path $outFile)) { return "" }
    $t = Get-Content $outFile -Raw
    if ($null -eq $t) { return "" }
    return $t.Trim()
}

function Focus-Target([IntPtr]$hwnd) {
    for ($i = 0; $i -lt 6; $i++) {
        if ([UndoInput]::ForceForeground($hwnd)) { return }
        Start-Sleep -Milliseconds 300
    }
    throw "Could not bring the target to the foreground"
}

function Dictate([IntPtr]$hwnd) {
    Focus-Target $hwnd
    [UndoInput]::Down([UndoInput]::VK_RCONTROL)
    Start-Sleep -Milliseconds 1200
    [UndoInput]::Up([UndoInput]::VK_RCONTROL)
    Start-Sleep -Seconds 4
}

function Get-Vk([string]$name) {
    switch ($name) {
        "Ctrl" { 0x11 }
        "Alt" { 0x12 }
        "Shift" { 0x10 }
        "Z" { 0x5A }
        "U" { 0x55 }
        "X" { 0x58 }
        "C" { 0x43 }
        "Esc" { 0x1B }
        default { throw "Unknown key in -UndoChord: $name" }
    }
}

function Invoke-UndoChord {
    $parts = $UndoChord -split '\+'
    if ($parts.Length -ne 3) { throw "-UndoChord must be Mod+Mod+Key, e.g. Ctrl+Alt+Z" }
    [UndoInput]::Chord((Get-Vk $parts[0]), (Get-Vk $parts[1]), (Get-Vk $parts[2]))
}

try {
    $a = Start-Target $outA
    $targetA = $a.Proc
    $b = Start-Target $outB
    $targetB = $b.Proc

    $debugLog = Join-Path $env:TEMP "hinglish-e2e-undo-debug.log"
    Remove-Item $debugLog -ErrorAction SilentlyContinue
    $env:HINGLISH_TEST_WAV = $wavPath
    $env:HINGLISH_DEBUG_LOG = $debugLog
    $env:HINGLISH_TEST_TARGET_EXE = "pwsh.exe"
    $testSettings = Join-Path $env:TEMP "hinglish-e2e-settings.json"
    Remove-Item $testSettings -ErrorAction SilentlyContinue
    if ($SettingsJson) {
        Set-Content -Path $testSettings -Value $SettingsJson -Encoding utf8
    }
    $env:HINGLISH_TEST_SETTINGS = $testSettings
    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
    Start-Sleep -Seconds $StartupWaitSeconds

    # 1. Dictate into A.
    Dictate $a.Hwnd
    $first = Read-Target $outA
    if ($first -ne $Expected) {
        Write-Host "Round 1 FAIL: expected '$Expected', got '$first'"
        exit 1
    }
    Write-Host "Round 1 PASS: dictated '$first'"

    # 2. Undo in A.
    Focus-Target $a.Hwnd
    Invoke-UndoChord
    Start-Sleep -Milliseconds 1500
    $afterUndo = Read-Target $outA
    if ($afterUndo -ne "") {
        Write-Host "Round 2 FAIL: expected empty after undo, got '$afterUndo'"
        exit 1
    }
    Write-Host "Round 2 PASS: undo removed the text"

    # 3. Dictate into A again, then try undo while B is focused.
    Dictate $a.Hwnd
    $second = Read-Target $outA
    if ($second -ne $Expected) {
        Write-Host "Round 3 FAIL: expected '$Expected', got '$second'"
        exit 1
    }
    Focus-Target $b.Hwnd
    Invoke-UndoChord
    Start-Sleep -Milliseconds 1500
    $stillThere = Read-Target $outA
    $bText = Read-Target $outB
    if ($stillThere -ne $Expected -or $bText -ne "") {
        Write-Host "Round 3 FAIL: undo in wrong window changed text (A='$stillThere', B='$bText')"
        exit 1
    }
    Write-Host "Round 3 PASS: undo refused in a different window"

    Write-Host "--- app debug log ---"
    if (Test-Path $debugLog) { Get-Content $debugLog | Select-Object -Last 25 }
    Write-Host "ALL PASS"
    exit 0
}
finally {
    Stop-TestProcesses
}
