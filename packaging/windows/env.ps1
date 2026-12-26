# Sets the variables a Windows build needs, in the current PowerShell session:
#   . packaging\windows\env.ps1
# -Deps is the folder with "vcpkg" (freerdp, openssl, zlib, libjpeg-turbo, pkgconf
# for x64-windows) and "libvncserver" (LibVNCServer 0.9.15 installed there by CMake).
param([string]$Deps = $(if ($env:BROSSH_DEPS) { $env:BROSSH_DEPS } else { Join-Path $env:USERPROFILE 'brossh-deps' }))

$vcpkg = Join-Path $Deps 'vcpkg\installed\x64-windows'
$vnc = Join-Path $Deps 'libvncserver'
$pkgconf = Join-Path $vcpkg 'tools\pkgconf\pkgconf.exe'
foreach ($path in $pkgconf, (Join-Path $vcpkg 'lib\pkgconfig\freerdp3.pc'), (Join-Path $vnc 'lib\pkgconfig\libvncclient.pc')) {
    if (-not (Test-Path $path)) { throw "missing build dependency: $path" }
}
if (-not $env:LIBCLANG_PATH) { $env:LIBCLANG_PATH = Join-Path $env:ProgramFiles 'LLVM\bin' }
if (-not (Test-Path (Join-Path $env:LIBCLANG_PATH 'libclang.dll'))) { throw 'libclang.dll not found: install LLVM or set LIBCLANG_PATH' }
$env:PKG_CONFIG = $pkgconf
$env:PKG_CONFIG_PATH = "$vcpkg\lib\pkgconfig;$vnc\lib\pkgconfig"
$env:OPENSSL_DIR = $vcpkg
$env:AWS_LC_SYS_PREBUILT_NASM = '1'
$env:BROSSH_DLL_DIRS = "$vcpkg\bin;$vnc\bin"
if (-not $env:Path.StartsWith($env:BROSSH_DLL_DIRS)) { $env:Path = "$env:BROSSH_DLL_DIRS;$env:Path" }
