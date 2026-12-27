# Automated end-to-end test of the Tauri app without speaking into the microphone.
#
# It launches a dedicated WinForms text box (scripts/e2e-target.ps1), starts the app with
# HINGLISH_TEST_WAV=<wav> (a test hook that makes the worker use the WAV instead of the
# microphone), simulates holding Ctrl+Alt+Space, waits for transcription + typing, then reads
# the text box content from a file and compares it with -Expected.
#
# Safety: the script verifies that the test text box is the foreground window before pressing
# the hotkey and before reading; it aborts instead of typing into whatever window is in front.
#
# Usage:
#   .\scripts\e2e-test.ps1
#   .\scripts\e2e-test.ps1 -Wav crates\bench\recordings\silence_01.wav -ExpectEmpty
#   .\scripts\e2e-test.ps1 -Wav crates\bench\recordings\my_test.wav -Expected "Kal morning das baje meeting hai."

param(
    [string]$Wav = "crates\bench\recordings\my_test.wav",
    [string]$Expected = "Kal morning das baje meeting hai.",
    [int]$StartupWaitSeconds = 14,
    [int]$ModifierHoldMs = 0,
    [switch]$HideSettings,
    [switch]$UseMic,
    [switch]$Combo,
    [switch]$Paste,
    [switch]$Toggle,
    [switch]$Cancel,
    [string]$SettingsJson = "",
    [string]$WordBank = "",
    [switch]$ExpectEmpty
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe (run scripts\build-app.ps1)" }
$wavPath = (Resolve-Path $Wav).Path
$targetScript = Join-Path $PSScriptRoot "e2e-target.ps1"
$outFile = Join-Path $env:TEMP "hinglish-e2e-target.txt"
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
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    public const uint WM_CLOSE = 0x0010;
    public static void CloseWindow(IntPtr hwnd) { PostMessage(hwnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero); }
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_SPACE = 0x20, VK_RCONTROL = 0xA3, VK_ESCAPE = 0x1B;
    public const uint KEYUP = 0x0002;
    public static void Down(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), 0, UIntPtr.Zero); }
    public static void Up(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), KEYUP, UIntPtr.Zero); }
    public static bool ForceForeground(IntPtr hwnd) {
        ShowWindow(hwnd, 9); // SW_RESTORE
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
$target = $null

function Stop-TestProcesses {
    if ($app) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    if ($target) { Stop-Process -Id $target.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item Env:HINGLISH_TEST_WAV -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_DEBUG_LOG -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_TARGET_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_HOTKEY -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_WORD_BANK -ErrorAction SilentlyContinue
    Remove-Item Env:HINGLISH_TEST_SETTINGS -ErrorAction SilentlyContinue
}

try {
    # 1. Start the dedicated WinForms text box target.
    $pwsh = (Get-Process -Id $PID).Path
    $target = Start-Process -FilePath $pwsh -ArgumentList "-NoProfile", "-STA", "-File", "`"$targetScript`"", "-OutFile", "`"$outFile`"" -PassThru
    $targetHwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 40 -and $targetHwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 250
        $target.Refresh()
        if ($target.MainWindowHandle -ne 0) { $targetHwnd = $target.MainWindowHandle }
    }
    if ($targetHwnd -eq [IntPtr]::Zero) { throw "Could not find the E2E target window" }

    # 2. Start the app with the test WAV hook and debug log.
    $debugLog = Join-Path $env:TEMP "hinglish-e2e-debug.log"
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
    if ($SettingsJson) {
        Set-Content -Path $testSettings -Value $SettingsJson -Encoding utf8
    } elseif ($Toggle -or $Paste) {
        $obj = @{}
        if ($Paste) {
            $obj["injection_mode"] = "paste"
            $obj["paste_delay_ms"] = 250
        }
        if ($Toggle) {
            $obj["ptt_mode"] = "toggle"
        }
        Set-Content -Path $testSettings -Value ($obj | ConvertTo-Json -Compress) -Encoding utf8
    }
    if ($Combo) {
        $env:HINGLISH_TEST_HOTKEY = "Ctrl+Alt+Space"
    } else {
        Remove-Item Env:HINGLISH_TEST_HOTKEY -ErrorAction SilentlyContinue
    }
    if ($WordBank) {
        $env:HINGLISH_TEST_WORD_BANK = $WordBank
    } else {
        Remove-Item Env:HINGLISH_TEST_WORD_BANK -ErrorAction SilentlyContinue
    }
    if ($Paste) {
        # The app refuses to overwrite non-text clipboard data (images/files) by design, so give
        # the paste test a text sentinel it can restore and verify.
        Set-Clipboard -Value "hinglish-e2e-sentinel"
    }
    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
    Start-Sleep -Seconds $StartupWaitSeconds

    if ($HideSettings) {
        $app.Refresh()
        if ($app.MainWindowHandle -ne 0) {
            [NativeInput]::CloseWindow($app.MainWindowHandle)
            Start-Sleep -Milliseconds 800
        }
    }

    # 3. Focus the target and verify it is really the foreground window.
    $focused = $false
    for ($i = 0; $i -lt 6 -and -not $focused; $i++) {
        $focused = [NativeInput]::ForceForeground($targetHwnd)
        if (-not $focused) { Start-Sleep -Milliseconds 300 }
    }
    if (-not $focused) {
        throw "Could not bring the E2E target to the foreground; aborting before typing"
    }

    # 4. Hold PTT, then release. Default binding is the single Right Ctrl key; -Combo tests
    # Ctrl+Alt+Space via HINGLISH_TEST_HOTKEY. -Toggle tests toggle mode (tap once to start,
    # tap again to stop). With the real microphone, hold longer so the stream has time to start
    # and capture a few seconds of room audio (use -ExpectEmpty).
    $holdMs = if ($UseMic) { 3000 } else { 1200 }
    if ($Cancel) {
        # Hold PTT, then press the cancel chord (Ctrl+Alt+Esc) while recording. Nothing may be
        # typed after releasing PTT.
        if ($Combo) {
            [NativeInput]::Down([NativeInput]::VK_CONTROL)
            [NativeInput]::Down([NativeInput]::VK_MENU)
            [NativeInput]::Down([NativeInput]::VK_SPACE)
        } else {
            [NativeInput]::Down([NativeInput]::VK_RCONTROL)
        }
        Start-Sleep -Milliseconds 600
        [NativeInput]::Down([NativeInput]::VK_CONTROL)
        [NativeInput]::Down([NativeInput]::VK_MENU)
        [NativeInput]::Down([NativeInput]::VK_ESCAPE)
        Start-Sleep -Milliseconds 80
        [NativeInput]::Up([NativeInput]::VK_ESCAPE)
        [NativeInput]::Up([NativeInput]::VK_MENU)
        [NativeInput]::Up([NativeInput]::VK_CONTROL)
        Start-Sleep -Milliseconds 150
        if ($Combo) {
            [NativeInput]::Up([NativeInput]::VK_SPACE)
            [NativeInput]::Up([NativeInput]::VK_MENU)
            [NativeInput]::Up([NativeInput]::VK_CONTROL)
        } else {
            [NativeInput]::Up([NativeInput]::VK_RCONTROL)
        }
    } elseif ($Toggle) {
        for ($tap = 1; $tap -le 2; $tap++) {
            if ($Combo) {
                [NativeInput]::Down([NativeInput]::VK_CONTROL)
                [NativeInput]::Down([NativeInput]::VK_MENU)
                [NativeInput]::Down([NativeInput]::VK_SPACE)
                Start-Sleep -Milliseconds 80
                [NativeInput]::Up([NativeInput]::VK_SPACE)
                [NativeInput]::Up([NativeInput]::VK_MENU)
                [NativeInput]::Up([NativeInput]::VK_CONTROL)
            } else {
                [NativeInput]::Down([NativeInput]::VK_RCONTROL)
                Start-Sleep -Milliseconds 80
                [NativeInput]::Up([NativeInput]::VK_RCONTROL)
            }
            if ($tap -eq 1) {
                $toggleHold = if ($UseMic) { 3000 } else { 800 }
                Start-Sleep -Milliseconds $toggleHold
            }
        }
    } elseif ($Combo) {
        [NativeInput]::Down([NativeInput]::VK_CONTROL)
        [NativeInput]::Down([NativeInput]::VK_MENU)
        [NativeInput]::Down([NativeInput]::VK_SPACE)
        Start-Sleep -Milliseconds $holdMs
        [NativeInput]::Up([NativeInput]::VK_SPACE)
        if ($ModifierHoldMs -gt 0) { Start-Sleep -Milliseconds $ModifierHoldMs }
        [NativeInput]::Up([NativeInput]::VK_MENU)
        [NativeInput]::Up([NativeInput]::VK_CONTROL)
    } else {
        [NativeInput]::Down([NativeInput]::VK_RCONTROL)
        Start-Sleep -Milliseconds $holdMs
        [NativeInput]::Up([NativeInput]::VK_RCONTROL)
    }

    # 5. Wait for transcription + typing, then read the target text box.
    Start-Sleep -Seconds 4
    $actual = ""
    if (Test-Path $outFile) { $actual = (Get-Content $outFile -Raw) }
    if ($null -eq $actual) { $actual = "" }
    $actual = $actual.Trim()

    Write-Host "Expected: '$Expected'"
    Write-Host "Actual:   '$actual'"
    Write-Host "--- app debug log ---"
    if (Test-Path $debugLog) { Get-Content $debugLog | Select-Object -Last 20 } else { Write-Host "(no debug log)" }

    if ($Cancel) {
        $logText = if (Test-Path $debugLog) { Get-Content $debugLog -Raw } else { "" }
        $cancelled = $logText -match "recording cancelled"
        $regs = ([regex]::Matches($logText, "cancel chord .* registered")).Count
        $unregs = ([regex]::Matches($logText, "cancel chord .* unregistered")).Count
        Write-Host "Cancel log: cancelled=$cancelled registered=$regs unregistered=$unregs"
        if ($actual -eq "" -and $cancelled -and $regs -ge 1 -and $regs -eq $unregs) {
            Write-Host "PASS (cancelled, nothing typed, chord cleanup balanced)"
            exit 0
        }
        Write-Host "FAIL (cancel test)"
        exit 1
    }
    if ($ExpectEmpty) {
        if ($actual -eq "") { Write-Host "PASS (nothing typed)"; exit 0 }
        Write-Host "FAIL (expected empty)"
        exit 1
    }
    if ($actual -eq $Expected) {
        if ($Paste) {
            Start-Sleep -Milliseconds 350
            $restored = Get-Clipboard -Raw
            if ($restored -ne "hinglish-e2e-sentinel") {
                Write-Host "FAIL (clipboard not restored: '$restored')"
                exit 1
            }
            Write-Host "PASS (clipboard sentinel restored)"
            exit 0
        }
        Write-Host "PASS"
        exit 0
    }
    Write-Host "FAIL"
    exit 1
}
finally {
    Stop-TestProcesses
}
