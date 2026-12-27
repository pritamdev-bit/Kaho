# Builds the Windows installers (NSIS .exe + MSI) via the Tauri bundler.
#
# Uses the same build environment as scripts/build-app.ps1 (VS 2022 C++ tools, Ninja, libclang,
# Vulkan SDK, CARGO_TARGET_DIR) and passes `--features vulkan,custom-protocol` so the production
# webview embeds dist/ instead of loading the Vite dev server.
#
# The installer is NOT code-signed: no Authenticode certificate is configured on this machine.
# Windows SmartScreen will warn on first run. To sign later, configure
# `bundle.windows.{digestAlgorithm, certificateThumbprint, timestampUrl}` in
# src-tauri/tauri.conf.json (or the TAURI_SIGNING_* environment variables) with a real
# certificate before running this script.
param(
    [string]$VulkanSdk = $env:VULKAN_SDK,
    [string]$TargetDir = "D:\t",
    [string]$LibClangPath = $env:LIBCLANG_PATH,
    [string]$VcVars = "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
    [string]$Features = "vulkan,custom-protocol"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $VulkanSdk) {
    $VulkanSdk = "C:\Users\manda\AppData\Local\Temp\opencode\vulkan-sdk\sdk"
}
if (-not (Test-Path (Join-Path $VulkanSdk "Lib\vulkan-1.lib"))) {
    throw "Vulkan SDK not found at '$VulkanSdk' (missing Lib\vulkan-1.lib). Set VULKAN_SDK or pass -VulkanSdk."
}
if (-not $LibClangPath) {
    $LibClangPath = Join-Path $env:APPDATA "Python\Python314\site-packages\clang\native"
}
if (-not (Test-Path (Join-Path $LibClangPath "libclang.dll"))) {
    throw "libclang.dll not found at '$LibClangPath'. Set LIBCLANG_PATH or pass -LibClangPath."
}
if (-not (Test-Path (Join-Path $root "dist\index.html"))) {
    throw "Frontend dist/ missing. Run 'npm install' and 'npm run build' first."
}
if (-not (Test-Path (Join-Path $root "node_modules\.bin\tauri.cmd"))) {
    throw "Tauri CLI not found. Run 'npm install' first."
}

$pyScripts = Join-Path $env:APPDATA "Python\Python314\Scripts"
$ninjaDir = "C:\Users\manda\AppData\Local\Programs\Python\Python313\Scripts"

# The Tauri CLI spawns `cargo build` and the NSIS/WiX bundlers; all of them must inherit the
# MSVC environment and tool locations from the same cmd process.
$cmd = "`"$VcVars`" >nul && set `"PATH=$pyScripts;$ninjaDir;%PATH%`" && set `"LIBCLANG_PATH=$LibClangPath`" && set `"VULKAN_SDK=$VulkanSdk`" && set `"CMAKE_GENERATOR=Ninja`" && set `"CARGO_TARGET_DIR=$TargetDir`" && call node_modules\.bin\tauri.cmd build --features $Features"
cmd /c $cmd
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$bundleDir = Join-Path $TargetDir "release\bundle"
if (-not (Test-Path $bundleDir)) {
    throw "Expected bundle directory not found: $bundleDir"
}
$destDir = Join-Path $root "target\release\bundle"
New-Item -ItemType Directory -Force -Path $destDir | Out-Null
Copy-Item (Join-Path $bundleDir "*") $destDir -Recurse -Force
$builtExe = Join-Path $TargetDir "release\hinglish-voice-agent.exe"
if (Test-Path $builtExe) {
    Copy-Item $builtExe (Join-Path $root "target\release\hinglish-voice-agent.exe") -Force
}

Write-Host ""
Write-Host "Built bundles (copied to target\release\bundle):"
Get-ChildItem $destDir -Recurse -File |
    Where-Object { $_.Extension -in ".exe", ".msi" } |
    ForEach-Object { Write-Host ("  {0} ({1:N1} MB)" -f $_.FullName, ($_.Length / 1MB)) }
Write-Host "Signing: UNSIGNED (no code-signing certificate configured)."
