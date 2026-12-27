# Automated end-to-end test targeting Windows 11 Notepad (WinUI / RichEditD2DPT).
#
# Launches Notepad with a unique temp file, starts the app with HINGLISH_TEST_WAV, simulates
# holding Ctrl+Alt+Space, waits for transcription + typing, then reads the editor text through
# UI Automation (TextPattern) and compares it with -Expected.
#
# Safety: Notepad restores the user's previous tabs, so this script only closes the tab it
# opened (Ctrl+W, then "Don't save" if prompted) and never kills Notepad.
#
# Usage:
#   .\scripts\e2e-notepad.ps1
#   .\scripts\e2e-notepad.ps1 -Wav crates\bench\recordings\long_01.wav -Expected "Kal subah nau baje se gyaarah baje tak team ke saath sprint planning ki meeting hai aur usmen ham next release ke tasks discuss karenge."

param(
    [string]$Wav = "crates\bench\recordings\my_test.wav",
    [string]$Expected = "Kal morning das baje meeting hai.",
    [int]$StartupWaitSeconds = 14,
    [int]$HoldMs = 1200,
    [int]$WaitAfterReleaseSeconds = 5
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe (run scripts\build-app.ps1)" }
$wavPath = (Resolve-Path $Wav).Path
$id = [Guid]::NewGuid().ToString("N").Substring(0, 8)
$noteFile = Join-Path $env:TEMP "hinglish-e2e-notepad-$id.txt"
Set-Content -Path $noteFile -Value "" -NoNewline -Encoding utf8

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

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
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_SPACE = 0x20, VK_W = 0x57, VK_RCONTROL = 0xA3;
    public const uint KEYUP = 0x0002;
    public static void Down(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), 0, UIntPtr.Zero); }
    public static void Up(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), KEYUP, UIntPtr.Zero); }
    public static void CtrlW() { Down(VK_CONTROL); Thread.Sleep(50); Down(VK_W); Thread.Sleep(80); Up(VK_W); Thread.Sleep(50); Up(VK_CONTROL); }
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

function Find-NotepadWindow([string]$needle) {
    Get-Process notepad -ErrorAction SilentlyContinue |
        Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle -like "*$needle*" } |
        Select-Object -First 1
}

function Get-NotepadText([IntPtr]$hwnd) {
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
    $cond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
        [System.Windows.Automation.ControlType]::Document)
    $doc = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
    if ($null -eq $doc) { return "" }
    $tp = $doc.GetCurrentPattern([System.Windows.Automation.TextPattern]::Pattern)
    return $tp.DocumentRange.GetText(-1)
}

function Close-OurNotepadTab([IntPtr]$hwnd, [string]$needle) {
    $win = Find-NotepadWindow $needle
    if (-not $win) { return }
    [NativeInput]::ForceForeground($win.MainWindowHandle) | Out-Null
    Start-Sleep -Milliseconds 200
    [NativeInput]::CtrlW()
    Start-Sleep -Milliseconds 800
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($win.MainWindowHandle)
    $btnCond = New-Object System.Windows.Automation.PropertyCondition(
        [System.Windows.Automation.AutomationElement]::NameProperty, "Don't save")
    $btn = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $btnCond)
    if ($btn) {
        $btn.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        Start-Sleep -Milliseconds 500
    }
}

$app = $null
function Stop-TestProcesses {
    if ($app) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item Env:HINGLISH_TEST_WAV -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_DEBUG_LOG -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_TARGET_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_SETTINGS -ErrorAction SilentlyContinue
}

try {
    # 1. Open our temp file in Notepad and wait until it is the active tab.
    Start-Process notepad.exe -ArgumentList "`"$noteFile`"" | Out-Null
    $noteWin = $null
    for ($i = 0; $i -lt 40 -and $null -eq $noteWin; $i++) {
        Start-Sleep -Milliseconds 250
        $noteWin = Find-NotepadWindow $id
    }
    if ($null -eq $noteWin) { throw "Could not find the Notepad window for $id" }
    $noteHwnd = $noteWin.MainWindowHandle

    # 2. Start the app with the test WAV hook and debug log.
    $debugLog = Join-Path $env:TEMP "hinglish-e2e-notepad-debug.log"
    Remove-Item $debugLog -ErrorAction SilentlyContinue
    $env:HINGLISH_TEST_WAV = $wavPath
    $env:HINGLISH_DEBUG_LOG = $debugLog
    $env:HINGLISH_TEST_TARGET_EXE = "Notepad.exe"
    $testSettings = Join-Path $env:TEMP "hinglish-e2e-settings.json"
    Remove-Item $testSettings -ErrorAction SilentlyContinue
    $env:HINGLISH_TEST_SETTINGS = $testSettings
    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
    Start-Sleep -Seconds $StartupWaitSeconds

    # 3. Focus Notepad and verify it is really the foreground window.
    $focused = $false
    for ($i = 0; $i -lt 6 -and -not $focused; $i++) {
        $focused = [NativeInput]::ForceForeground($noteHwnd)
        if (-not $focused) { Start-Sleep -Milliseconds 300 }
    }
    if (-not $focused) {
        throw "Could not bring Notepad to the foreground; aborting before typing"
    }

    # 4. Hold PTT (default binding: single Right Ctrl key), then release.
    [NativeInput]::Down([NativeInput]::VK_RCONTROL)
    Start-Sleep -Milliseconds $HoldMs
    [NativeInput]::Up([NativeInput]::VK_RCONTROL)

    # 5. Wait for transcription + typing, then read the Notepad editor text.
    Start-Sleep -Seconds $WaitAfterReleaseSeconds
    $actual = ""
    try { $actual = (Get-NotepadText $noteHwnd) } catch { $actual = "<UIA error: $($_.Exception.Message)>" }
    if ($null -eq $actual) { $actual = "" }
    $actual = $actual.Trim()

    Write-Host "Expected: '$Expected'"
    Write-Host "Actual:   '$actual'"
    Write-Host "--- app debug log ---"
    if (Test-Path $debugLog) { Get-Content $debugLog | Select-Object -Last 20 } else { Write-Host "(no debug log)" }

    if ($actual -eq $Expected) { Write-Host "PASS"; exit 0 }
    Write-Host "FAIL"
    exit 1
}
finally {
    try { Close-OurNotepadTab $noteHwnd $id } catch { }
    Stop-TestProcesses
    Remove-Item $noteFile -ErrorAction SilentlyContinue
}
