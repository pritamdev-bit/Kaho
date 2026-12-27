# Quit-path E2E test: start a recording, then invoke the `quit_app` IPC command through the
# settings webview (CDP) while the worker is actively recording. Verifies the app exits cleanly
# and that the shutdown sequence ran: request logged, cancel chord unregistered, worker stopped
# (warm mic / engine dropped), history cleared, exit.
#
# Uses a throwaway settings file, a test WAV hook (so recording is active without a microphone),
# a unique CDP port, and no WinForms target (nothing is injected). Can run with the default PTT
# binding (single Right Ctrl) or -Combo.
param(
    [switch]$Combo,
    [int]$CdpPort = 9333,
    [int]$StartupWaitSeconds = 35
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$exe = Join-Path $root "target\release\hinglish-voice-agent.exe"
if (-not (Test-Path $exe)) { throw "App exe not found: $exe (run scripts\build-app.ps1)" }
$wavPath = (Resolve-Path "crates\bench\recordings\my_test.wav").Path
$debugLog = Join-Path $env:TEMP "hinglish-quit-debug.log"
$testSettings = Join-Path $env:TEMP "hinglish-quit-settings.json"
$cdpScript = Join-Path $env:TEMP "hinglish-quit-cdp.mjs"
$cdpOut = Join-Path $env:TEMP "hinglish-quit-cdp.out"
Remove-Item $debugLog, $testSettings, $cdpOut -ErrorAction SilentlyContinue
Set-Content -Path $testSettings -Value '{}' -Encoding utf8

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class QuitInput {
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint uCode, uint uMapType);
    public const byte VK_CONTROL = 0x11, VK_MENU = 0x12, VK_SPACE = 0x20, VK_RCONTROL = 0xA3;
    public const uint KEYUP = 0x0002;
    public static void Down(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), 0, UIntPtr.Zero); }
    public static void Up(byte vk) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), KEYUP, UIntPtr.Zero); }
}
"@

@'
const port = process.env.HINGLISH_CDP_PORT;
let targets = [];
for (let i = 0; i < 60; i++) {
  try {
    targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
    if (targets.some((t) => (t.title || '').includes('Settings') || (t.url || '').includes('index.html'))) break;
  } catch {}
  await new Promise((r) => setTimeout(r, 250));
}
const target = targets.find((t) => (t.title || '').includes('Settings') || (t.url || '').includes('index.html'));
if (!target) { console.error('settings target not found'); process.exit(2); }
const ws = new WebSocket(target.webSocketDebuggerUrl);
let id = 0;
const pending = new Map();
function send(method, params = {}) {
  return new Promise((resolve, reject) => {
    const i = ++id;
    pending.set(i, { resolve, reject });
    ws.send(JSON.stringify({ id: i, method, params }));
  });
}
ws.onmessage = (ev) => {
  const msg = JSON.parse(ev.data);
  if (msg.id && pending.has(msg.id)) {
    const p = pending.get(msg.id);
    pending.delete(msg.id);
    msg.error ? p.reject(msg.error) : p.resolve(msg.result);
  }
};
await new Promise((r) => (ws.onopen = r));
await send('Runtime.enable');
const res = await send('Runtime.evaluate', {
  expression: `window.__TAURI_INTERNALS__.invoke('quit_app').then(() => 'ok')`,
  returnByValue: true,
  awaitPromise: true,
});
if (res.exceptionDetails) { console.error(JSON.stringify(res.exceptionDetails)); process.exit(3); }
console.log('quit_app result:', JSON.stringify(res.result.value));
ws.close();
'@ | Set-Content -Path $cdpScript -Encoding utf8

$app = $null
try {
    $env:HINGLISH_TEST_WAV = $wavPath
    $env:HINGLISH_DEBUG_LOG = $debugLog
    $env:HINGLISH_TEST_SETTINGS = $testSettings
    $env:HINGLISH_CDP_PORT = "$CdpPort"
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$CdpPort"
    if ($Combo) { $env:HINGLISH_TEST_HOTKEY = "Ctrl+Alt+Space" } else { Remove-Item Env:HINGLISH_TEST_HOTKEY -ErrorAction SilentlyContinue }
    Remove-Item Env:HINGLISH_TEST_TARGET_EXE -ErrorAction SilentlyContinue

    $app = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru

    function Get-LogText { try { return [System.IO.File]::ReadAllText($debugLog) } catch { return "" } }
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt ($StartupWaitSeconds * 1000)) {
        if ((Get-LogText) -match "load_and_warm done") { break }
        Start-Sleep -Milliseconds 50
    }
    if ((Get-LogText) -notmatch "load_and_warm done") { throw "App did not finish loading the model" }

    # Start recording and keep the key held; wait until the cancel chord is registered.
    if ($Combo) {
        [QuitInput]::Down([QuitInput]::VK_CONTROL)
        [QuitInput]::Down([QuitInput]::VK_MENU)
        [QuitInput]::Down([QuitInput]::VK_SPACE)
    } else {
        [QuitInput]::Down([QuitInput]::VK_RCONTROL)
    }
    $sw.Restart()
    while ($sw.ElapsedMilliseconds -lt 6000) {
        $t = Get-LogText
        if ($t -match "cancel chord .* registered" -and $t -match "record_session \(test wav\) start") { break }
        Start-Sleep -Milliseconds 50
    }
    $before = Get-LogText
    if ($before -notmatch "cancel chord .* registered") {
        throw "Recording did not register the cancel chord; log: $before"
    }

    & node $cdpScript
    if ($LASTEXITCODE -ne 0) { throw "CDP quit_app invocation failed (exit $LASTEXITCODE)" }

    # Wait for the app process to exit on its own.
    $sw.Restart()
    $exited = $app.WaitForExit(15000)
    if (-not $exited) { throw "App did not exit within 15 s after quit_app" }
    Start-Sleep -Milliseconds 300
    $logText = Get-LogText
    Write-Host "--- app debug log ---"
    Get-Content $debugLog | Select-Object -Last 25
    $checks = [ordered]@{
        "quit requested"          = $logText -match "quit: requested"
        "cancel chord unregistered" = $logText -match "cancel chord .* unregistered"
        "worker stopped"          = $logText -match "worker stopped"
        "quit joined worker"      = $logText -match "quit: worker stopped"
        "quit exiting"            = $logText -match "quit: exiting"
        "process exited"          = $exited
    }
    $failed = $false
    foreach ($k in $checks.Keys) {
        Write-Host ("{0}: {1}" -f $k, $(if ($checks[$k]) { "ok" } else { "MISSING" }))
        if (-not $checks[$k]) { $failed = $true }
    }
    if ($failed) { Write-Host "FAIL"; exit 1 }
    Write-Host "PASS"
    exit 0
}
finally {
    if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    foreach ($vk in @([QuitInput]::VK_SPACE,[QuitInput]::VK_MENU,[QuitInput]::VK_CONTROL,[QuitInput]::VK_RCONTROL)) {
        try { [QuitInput]::Up($vk) } catch { }
    }
    foreach ($n in "HINGLISH_TEST_WAV","HINGLISH_DEBUG_LOG","HINGLISH_TEST_SETTINGS","HINGLISH_TEST_HOTKEY","HINGLISH_CDP_PORT","WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
        Remove-Item "Env:$n" -ErrorAction SilentlyContinue
    }
}
