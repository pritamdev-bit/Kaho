# Builds hinglish-bench with the Vulkan backend and copies the binary to target\release.
#
# Why this script exists:
# - whisper-rs-sys needs VULKAN_SDK at build time (headers, vulkan-1.lib, glslc).
# - The workspace path is long; the nested Vulkan shader generator build exceeds the 250-char
#   MSVC object path limit with the default target dir, so we build into a short CARGO_TARGET_DIR.
# - Ninja + vcvars64 avoids the Visual Studio generator's try_compile failure in the nested
#   vulkan-shaders-gen project.
#
# Prerequisites: VS 2022 C++ tools, CMake, Ninja, libclang, and a Vulkan SDK layout with
# Include\vulkan\vulkan.h, Lib\vulkan-1.lib and Bin\glslc.exe (set VULKAN_SDK or pass -VulkanSdk).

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
if (-not (Test-Path $VcVars)) {
    throw "vcvars64.bat not found at '$VcVars'. Pass -VcVars with your Visual Studio path."
}

$pyScripts = Join-Path $env:APPDATA "Python\Python314\Scripts"
$ninjaDir = "C:\Users\manda\AppData\Local\Programs\Python\Python313\Scripts"

$cmd = "`"$VcVars`" >nul && set `"PATH=$pyScripts;$ninjaDir;%PATH%`" && set `"LIBCLANG_PATH=$LibClangPath`" && set `"VULKAN_SDK=$VulkanSdk`" && set `"CMAKE_GENERATOR=Ninja`" && set `"CARGO_TARGET_DIR=$TargetDir`" && cargo build --release -p hinglish-bench --features vulkan"
cmd /c $cmd
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

$built = Join-Path $TargetDir "release\hinglish-bench.exe"
Copy-Item $built (Join-Path $root "target\release\hinglish-bench.exe") -Force
Copy-Item $built (Join-Path $root "target\release\hinglish-bench-vulkan.exe") -Force
Write-Host "Built Vulkan binary -> target\release\hinglish-bench.exe"
