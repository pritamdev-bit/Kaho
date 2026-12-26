# Automated end-to-end test with Microsoft Word as the injection target.
# Requires Microsoft Word (COM automation). Uses HINGLISH_TEST_WAV so no microphone is needed.
param(
    [string]$Wav = "crates\bench\recordings\my_test.wav",
    [string]$Expected = "kal morning das baje meeting hai.",
    [int]$StartupWaitSeconds = 14,
    [int]$ModifierHoldMs = 0
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe" }
$wavPath = (Resolve-Path $Wav).Path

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
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_SPACE = 0x20, VK_RCONTROL = 0xA3;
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
    public static bool IsForeground(IntPtr hwnd) { return GetForegroundWindow() == hwnd; }
}
"@

$app = $null
$word = $null
$doc = $null

function Stop-TestProcesses {
    if ($app) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    if ($doc) { try { $doc.Close($false) } catch {} }
    if ($word) { try { $word.Quit() } catch {} }
    Remove-Item Env:HINGLISH_TEST_WAV -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_DEBUG_LOG -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_TARGET_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_SETTINGS -ErrorAction SilentlyContinue
}

try {
    $word = New-Object -ComObject Word.Application
    $word.Visible = $true
    $word.DisplayAlerts = 0
    $doc = $word.Documents.Add()
    Start-Sleep -Seconds 2
    $wordHwnd = [IntPtr]$word.ActiveWindow.Hwnd
    if ($wordHwnd -eq [IntPtr]::Zero) { throw "Could not get Word window handle" }

    $debugLog = Join-Path $env:TEMP "hinglish-e2e-word-debug.log"
    Remove-Item $debugLog -ErrorAction SilentlyContinue
    $env:HINGLISH_TEST_WAV = $wavPath
    $env:HINGLISH_DEBUG_LOG = $debugLog
    $env:HINGLISH_TEST_TARGET_EXE = "WINWORD.EXE"
    $testSettings = Join-Path $env:TEMP "hinglish-e2e-settings.json"
    Remove-Item $testSettings -ErrorAction SilentlyContinue
    $env:HINGLISH_TEST_SETTINGS = $testSettings
    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
    Start-Sleep -Seconds $StartupWaitSeconds

    if (-not [NativeInput]::ForceForeground($wordHwnd)) {
        throw "Could not bring Word to the foreground; aborting"
    }
    Start-Sleep -Milliseconds 400

    # Default PTT binding is the single Right Ctrl key.
    [NativeInput]::Down([NativeInput]::VK_RCONTROL)
    Start-Sleep -Milliseconds 1200
    [NativeInput]::Up([NativeInput]::VK_RCONTROL)

    Start-Sleep -Seconds 4
    $actual = ""
    try { $actual = $doc.Content.Text } catch { $actual = "<could not read document: $($_.Exception.Message)>" }
    if ($null -eq $actual) { $actual = "" }
    $actual = ($actual -replace "[\r\n\x07]", " ").Trim()

    Write-Host "Expected: '$Expected'"
    Write-Host "Actual:   '$actual'"
    Write-Host "--- app debug log ---"
    if (Test-Path $debugLog) { Get-Content $debugLog | Select-Object -Last 20 } else { Write-Host "(no debug log)" }

    if ($actual -eq $Expected) { Write-Host "PASS"; exit 0 }
    Write-Host "FAIL"
    exit 1
}
finally {
    Stop-TestProcesses
}
