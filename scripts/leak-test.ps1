# Leak protocol: runs many dictations through the full app pipeline in one session and samples
# memory every 10 rounds (plan.md Phase 6 / section 12.4). Uses the HINGLISH_TEST_WAV hook so
# no microphone is needed, a throwaway settings file, and a WinForms target window.
#
# Mix: normal dictations, cancel-chord aborts (Ctrl+Alt+Esc while recording), and max-length
# timeouts (hold PTT past max_seconds and never release early). A warm-up dictation runs first
# so the baseline is measured after buffers are allocated.
#
# Usage:
#   .\scripts\leak-test.ps1 -CsvOut "$env:TEMP\hinglish-leak.csv"
param(
    [string]$Wav = "crates\bench\recordings\my_test.wav",
    [int]$Rounds = 100,
    [int]$CancelRounds = 10,
    [int]$MaxLengthRounds = 2,
    [int]$WarmupRounds = 1,
    [int]$StartupWaitSeconds = 35,
    [string]$CsvOut = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe (run scripts\build-app.ps1)" }
$wavPath = (Resolve-Path $Wav).Path
$targetScript = Join-Path $PSScriptRoot "e2e-target.ps1"
$outFile = Join-Path $env:TEMP "hinglish-leak-target.txt"
$debugLog = Join-Path $env:TEMP "hinglish-leak-debug.log"
Remove-Item $outFile -ErrorAction SilentlyContinue
Remove-Item $debugLog -ErrorAction SilentlyContinue

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class LeakInput {
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint uCode, uint uMapType);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_ESCAPE = 0x1B, VK_A = 0x41, VK_DELETE = 0x2E, VK_RCONTROL = 0xA3;
    public const uint KEYUP = 0x0002;
    public static void Down(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), 0, UIntPtr.Zero); }
    public static void Up(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), KEYUP, UIntPtr.Zero); }
    public static void Tap(byte vk) { Down(vk); Thread.Sleep(40); Up(vk); }
    public static void CancelChord() {
        Down(VK_CONTROL); Thread.Sleep(30);
        Down(VK_MENU); Thread.Sleep(30);
        Down(VK_ESCAPE); Thread.Sleep(60);
        Up(VK_ESCAPE); Thread.Sleep(30);
        Up(VK_MENU); Thread.Sleep(30);
        Up(VK_CONTROL);
    }
    public static void SelectAllDelete() {
        Down(VK_CONTROL); Thread.Sleep(30);
        Down(VK_A); Thread.Sleep(50);
        Up(VK_A); Thread.Sleep(30);
        Up(VK_CONTROL); Thread.Sleep(60);
        Tap(VK_DELETE);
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
        Thread.Sleep(200);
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
    Remove-Item Env:HINGLISH_TEST_WORD_BANK -ErrorAction SilentlyContinue
}

function Get-LogText {
    # Open with shared read/write/delete: ReadAllText takes a share mode that blocks the app's
    # append-open, which would silently drop debug log lines while we poll.
    try {
        $share = [System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete
        $fs = [System.IO.FileStream]::new($debugLog, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
        try {
            $sr = [System.IO.StreamReader]::new($fs)
            try { return $sr.ReadToEnd() } finally { $sr.Dispose() }
        } finally { $fs.Dispose() }
    } catch { return "" }
}

function Get-Occurrences([string]$needle) {
    $text = Get-LogText
    if (-not $text) { return 0 }
    $count = 0
    $idx = 0
    while (($idx = $text.IndexOf($needle, $idx, [System.StringComparison]::Ordinal)) -ge 0) {
        $count++
        $idx += $needle.Length
    }
    return $count
}

function Wait-Occurrences([string]$needle, [int]$wanted, [int]$timeoutMs) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        if ((Get-Occurrences $needle) -ge $wanted) { return $true }
        Start-Sleep -Milliseconds 25
    }
    return ((Get-Occurrences $needle) -ge $wanted)
}

function Get-GpuMb([int]$procId) {
    try {
        $lines = & nvidia-smi --query-compute-apps=pid,used_memory --format=csv,noheader,nounits 2>$null
        foreach ($line in $lines) {
            $parts = "$line" -split ','
            if ($parts.Count -ge 2 -and $parts[0].Trim() -eq "$procId") {
                return [math]::Round([double]$parts[1].Trim(), 1)
            }
        }
    } catch { }
    return $null
}

$rows = New-Object System.Collections.Generic.List[object]
function Measure-App([string]$label, [int]$round, [string]$kind) {
    $app.Refresh()
    $p = Get-Process -Id $app.Id -ErrorAction Stop
    $gpu = Get-GpuMb $app.Id
    $row = [pscustomobject]@{
        Round       = $round
        Label       = $label
        Kind        = $kind
        WorkingMB   = [math]::Round($p.WorkingSet64 / 1MB, 1)
        PrivateMB   = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
        Handles     = $p.HandleCount
        Threads     = $p.Threads.Count
        GpuMB       = $gpu
        ElapsedSec  = 0
    }
    $rows.Add($row)
    return $row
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

    $env:HINGLISH_TEST_WAV = $wavPath
    $env:HINGLISH_DEBUG_LOG = $debugLog
    $env:HINGLISH_TEST_TARGET_EXE = "pwsh.exe"
    $testSettings = Join-Path $env:TEMP "hinglish-leak-settings.json"
    Remove-Item $testSettings -ErrorAction SilentlyContinue
    # max_seconds=5 so the max-length rounds finish quickly.
    Set-Content -Path $testSettings -Value '{"max_seconds":5}' -Encoding utf8
    $env:HINGLISH_TEST_SETTINGS = $testSettings
    Remove-Item Env:HINGLISH_TEST_WORD_BANK -ErrorAction SilentlyContinue

    $startedAt = Get-Date
    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
    if (-not (Wait-Occurrences "load_and_warm done" 1 ($StartupWaitSeconds * 1000))) {
        throw "App did not finish loading the model within $StartupWaitSeconds s"
    }
    Start-Sleep -Milliseconds 600

    $failures = 0
    $injectOk = Get-Occurrences "inject ok"
    $cancelledCount = Get-Occurrences "recording cancelled"
    $total = $Rounds + $WarmupRounds

    # Plan the round mix: cancel and max-length rounds spread evenly through the run.
    $kinds = @{}
    for ($i = 1; $i -le $MaxLengthRounds; $i++) {
        $r = [int][math]::Floor($i * $Rounds / ($MaxLengthRounds + 1))
        if ($r -ge 1 -and $r -le $Rounds) { $kinds[$r] = "maxlength" }
    }
    if ($CancelRounds -gt 0) {
        for ($i = 1; $i -le $CancelRounds; $i++) {
            $r = [int][math]::Floor($i * $Rounds / ($CancelRounds + 1))
            if ($r -ge 1 -and $r -le $Rounds -and -not $kinds.ContainsKey($r)) { $kinds[$r] = "cancel" }
        }
    }

    function Run-Dictation([string]$kind) {
        if (-not [LeakInput]::ForceForeground($targetHwnd)) { throw "Could not focus the target window" }
        if ($kind -eq "cancel") {
            $before = $cancelledCount
            [LeakInput]::Down([LeakInput]::VK_RCONTROL)
            Start-Sleep -Milliseconds 450
            [LeakInput]::CancelChord()
            Start-Sleep -Milliseconds 120
            [LeakInput]::Up([LeakInput]::VK_RCONTROL)
            if (-not (Wait-Occurrences "recording cancelled" ($before + 1) 6000)) {
                return $false
            }
            $script:cancelledCount = $before + 1
            return $true
        }
        if ($kind -eq "maxlength") {
            $before = $injectOk
            [LeakInput]::Down([LeakInput]::VK_RCONTROL)
            # Hold past max_seconds=5 and never release early: the worker must stop on its own.
            Start-Sleep -Milliseconds 5300
            [LeakInput]::Up([LeakInput]::VK_RCONTROL)
            if (-not (Wait-Occurrences "inject ok" ($before + 1) 8000)) {
                return $false
            }
            $script:injectOk = $before + 1
            return $true
        }
        # Normal dictation: clear the target, hold PTT briefly, release, wait for injection.
        [LeakInput]::SelectAllDelete()
        Start-Sleep -Milliseconds 120
        $before = $injectOk
        [LeakInput]::Down([LeakInput]::VK_RCONTROL)
        Start-Sleep -Milliseconds 220
        [LeakInput]::Up([LeakInput]::VK_RCONTROL)
        if (-not (Wait-Occurrences "inject ok" ($before + 1) 8000)) {
            return $false
        }
        $script:injectOk = $before + 1
        Start-Sleep -Milliseconds 80
        return $true
    }

    # Warm-up dictations (not counted in the measured rounds).
    for ($w = 1; $w -le $WarmupRounds; $w++) {
        if (-not (Run-Dictation "normal")) {
            Write-Host "Warm-up dictation failed"
            $failures++
        }
    }
    Start-Sleep -Milliseconds 600
    $actual = ""
    if (Test-Path $outFile) { $actual = ([System.IO.File]::ReadAllText($outFile)).Trim() }
    if ($actual -notmatch "Kal morning das baje meeting hai") {
        Write-Host "WARNING: warm-up target text unexpected: '$actual'"
    }

    $baseline = Measure-App "baseline" 0 ""
    Write-Host ("Baseline: WorkingSet={0} MB Private={1} MB Handles={2} Threads={3} GPU={4} MB" -f $baseline.WorkingMB, $baseline.PrivateMB, $baseline.Handles, $baseline.Threads, $baseline.GpuMB)

    for ($round = 1; $round -le $Rounds; $round++) {
        $kind = if ($kinds.ContainsKey($round)) { $kinds[$round] } else { "normal" }
        $ok = Run-Dictation $kind
        if (-not $ok) {
            $failures++
            Write-Host "Round $round ($kind) FAILED (timed out waiting for app log)"
        }
        if ($round % 10 -eq 0 -or $round -eq $Rounds) {
            $m = Measure-App "round-$round" $round $kind
            $m.ElapsedSec = [math]::Round(((Get-Date) - $startedAt).TotalSeconds, 1)
            Write-Host ("Round {0,3}: WorkingSet={1} MB Private={2} MB Handles={3} Threads={4} GPU={5} MB elapsed={6}s" -f $round, $m.WorkingMB, $m.PrivateMB, $m.Handles, $m.Threads, $m.GpuMB, $m.ElapsedSec)
        }
    }

    Start-Sleep -Milliseconds 500
    $logText = Get-LogText
    $injectErrors = ([regex]::Matches($logText, "inject error")).Count
    if ($injectErrors -gt 0) { $failures += $injectErrors }
    $registered = ([regex]::Matches($logText, "cancel chord .* registered")).Count
    $unregistered = ([regex]::Matches($logText, "cancel chord .* unregistered")).Count
    $cancelRegs = ([regex]::Matches($logText, "recording cancelled")).Count

    if ($CsvOut) {
        $rows | Export-Csv -Path $CsvOut -NoTypeInformation -Encoding utf8
        Write-Host "CSV written: $CsvOut"
    }

    $last = $rows[$rows.Count - 1]
    Write-Host ""
    Write-Host "--- summary ---"
    Write-Host ("Rounds: {0} normal/cancel/max-length mix ({1} cancel, {2} max-length) + {3} warm-up" -f $Rounds, $CancelRounds, $MaxLengthRounds, $WarmupRounds)
    Write-Host ("Injected OK: {0}; cancelled: {1}; inject errors: {2}" -f $injectOk, $cancelRegs, $injectErrors)
    Write-Host ("Cancel chord lifecycle: {0} registered, {1} unregistered (must be equal)" -f $registered, $unregistered)
    Write-Host ("WorkingSet: {0} MB -> {1} MB (delta {2} MB)" -f $baseline.WorkingMB, $last.WorkingMB, [math]::Round($last.WorkingMB - $baseline.WorkingMB, 1))
    Write-Host ("Private:    {0} MB -> {1} MB (delta {2} MB)" -f $baseline.PrivateMB, $last.PrivateMB, [math]::Round($last.PrivateMB - $baseline.PrivateMB, 1))
    if ($registered -ne $unregistered) {
        Write-Host "FAIL: cancel chord registration leak"
        $failures++
    }
    if ($failures -eq 0) {
        Write-Host "PASS"
        exit 0
    }
    Write-Host "FAIL ($failures failures)"
    Write-Host "--- app debug log tail ---"
    if (Test-Path $debugLog) { Get-Content $debugLog | Select-Object -Last 25 }
    exit 1
}
finally {
    Stop-TestProcesses
}
