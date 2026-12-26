# Builds the Tauri app (src-tauri) with the Vulkan backend and copies the exe to target\release.
# Prerequisites: npm install + npm run build (frontend dist/), VS 2022 C++ tools, CMake, Ninja,
# libclang, and a Vulkan SDK layout (see scripts/build-vulkan.ps1).

param(
    [string]$VulkanSdk = $env:VULKAN_SDK,
    [string]$TargetDir = "D:\t",
    [string]$LibClangPath = $env:LIBCLANG_PATH,
    [string]$VcVars = "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat"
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

$pyScripts = Join-Path $env:APPDATA "Python\Python314\Scripts"
$ninjaDir = "C:\Users\manda\AppData\Local\Programs\Python\Python313\Scripts"

# `custom-protocol` is required for a production build: without it Tauri compiles in dev mode
# and the webview tries to load `devUrl` (http://localhost:1420) instead of the bundled dist/.
$cmd = "`"$VcVars`" >nul && set `"PATH=$pyScripts;$ninjaDir;%PATH%`" && set `"LIBCLANG_PATH=$LibClangPath`" && set `"VULKAN_SDK=$VulkanSdk`" && set `"CMAKE_GENERATOR=Ninja`" && set `"CARGO_TARGET_DIR=$TargetDir`" && cargo build --release -p hinglish-voice-agent --features vulkan,custom-protocol"
cmd /c $cmd
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$built = Join-Path $TargetDir "release\hinglish-voice-agent.exe"
Copy-Item $built (Join-Path $root "target\release\hinglish-voice-agent.exe") -Force
Write-Host "Built app -> target\release\hinglish-voice-agent.exe"
