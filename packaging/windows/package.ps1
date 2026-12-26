# Builds dist\shibboleet-<version>-windows-x86_64: shibboleet.exe with the DLLs it needs, and a zip of it.
# -SkipBuild packages the exe already in target\release.  -Dist is another folder for the result.
param([string]$Deps, [switch]$SkipBuild, [string]$Dist)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if ($Deps) { . (Join-Path $PSScriptRoot 'env.ps1') -Deps $Deps } else { . (Join-Path $PSScriptRoot 'env.ps1') }

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Visual Studio C++ build tools not found' }
$dumpbin = Get-ChildItem "$vs\VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe" | Sort-Object FullName | Select-Object -Last 1
$crt = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1
$dirs = @($env:BROSSH_DLL_DIRS -split ';')
if ($crt) { $dirs += $crt.FullName }

# What the program uses, and by the import tables what these need; DLLs found in none of
# the folders belong to Windows. legacy.dll is loaded by name at run time: OpenSSL's MD4 and
# RC4, needed for NTLM logins over RDP.
$found = @{}
$queue = New-Object System.Collections.Queue
foreach ($name in 'freerdp3.dll', 'freerdp-client3.dll', 'winpr3.dll', 'vncclient.dll', 'libcrypto-3-x64.dll', 'legacy.dll') {
    $path = $dirs | ForEach-Object { Join-Path $_ $name } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $path) { throw "missing $name" }
    $found[$name] = $path
    $queue.Enqueue($path)
}
while ($queue.Count) {
    $names = & $dumpbin.FullName /nologo /dependents $queue.Dequeue() | ForEach-Object { if ($_ -match '^\s+(\S+\.dll)\s*$') { $Matches[1] } }
    foreach ($name in $names) {
        if ($found.ContainsKey($name.ToLower())) { continue }
        foreach ($dir in $dirs) {
            $path = Join-Path $dir $name
            if (Test-Path $path) { $found[$name.ToLower()] = $path; $queue.Enqueue($path); break }
        }
    }
}
if (-not $found.ContainsKey('vcruntime140.dll')) {
    Write-Warning 'Visual C++ runtime not found; target machines need the Microsoft Visual C++ Redistributable (x64).'
}

# The program gets the hashes of these DLLs and loads only them, everything else from the
# folder of Windows. So it must not need the Visual C++ runtime before it has checked it:
# that is linked in, while the universal runtime stays the one of Windows, shared by all.
if (-not $SkipBuild) {
    $env:BROSSH_LIBRARIES = @($found.Values | Sort-Object) -join ';'
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static -C link-arg=/NODEFAULTLIB:libucrt.lib -C link-arg=/DEFAULTLIB:ucrt.lib'
    Push-Location $repo
    try { & cargo build --release -p gui --bin shibboleet } finally {
        Pop-Location
        Remove-Item Env:BROSSH_LIBRARIES, Env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
    }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with code $LASTEXITCODE" }
}
$exe = Join-Path $repo 'target\release\shibboleet.exe'
if (-not (Test-Path $exe)) { throw "not built: $exe" }
# Whatever it needs right at the start has to be a part of Windows.
$delayed = $false
foreach ($line in & $dumpbin.FullName /nologo /dependents $exe) {
    if ($line -match 'delay load') { $delayed = $true }
    if ($line -notmatch '^\s+(\S+\.dll)\s*$') { continue }
    $name = $Matches[1]
    $ours = @($dirs | Where-Object { Test-Path (Join-Path $_ $name) }).Count -gt 0
    if ($ours -and -not $delayed) { throw "$name is loaded before it can be checked; build without -SkipBuild" }
    if ($ours -and -not $found.ContainsKey($name.ToLower())) { throw "$name is not in the list of libraries" }
}

$version = ([regex]'(?m)^version\s*=\s*"([^"]+)"').Match((Get-Content (Join-Path $repo 'Cargo.toml') -Raw)).Groups[1].Value
$name = "shibboleet-$version-windows-x86_64"
$dist = if ($Dist) { $Dist } else { Join-Path $repo 'dist' }
$out = Join-Path $dist $name
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory -Force "$out\licenses" | Out-Null
Copy-Item $exe $out
$found.Values | ForEach-Object { Copy-Item $_ $out }
Copy-Item (Join-Path $repo 'LICENSE'), (Join-Path $repo 'THIRD_PARTY_NOTICES.md') $out
# The AutoIt library with its description, all in one folder.
New-Item -ItemType Directory -Force "$out\autoit" | Out-Null
Copy-Item (Join-Path $repo 'automation\autoit\shiba') "$out\autoit" -Recurse
Copy-Item (Join-Path $repo 'automation\autoit\Shiba.au3'), (Join-Path $repo 'automation\autoit\FUNCTIONS.md'), (Join-Path $repo 'docs\AUTOMATION.md'), (Join-Path $repo 'docs\AUTOMATION-NAMES.md') "$out\autoit"
$readme = [IO.File]::ReadAllText((Join-Path $repo 'automation\autoit\README.md')).Replace('../../docs/', '')
# The last part is about the checks, which need the source code.
$readme = $readme.Substring(0, $readme.LastIndexOf("`n## "))
[IO.File]::WriteAllText("$out\autoit\README.md", $readme)
$share = Join-Path (Split-Path -Parent $dirs[0]) 'share'
foreach ($library in 'freerdp', 'openssl', 'zlib', 'libjpeg-turbo', 'cjson') {
    $file = Join-Path $share "$library\copyright"
    if (Test-Path $file) { Copy-Item $file "$out\licenses\$library.txt" }
}
foreach ($file in "$env:BROSSH_DEPS\libvncserver-src\COPYING", (Join-Path (Split-Path -Parent (Split-Path -Parent $dirs[1])) 'libvncserver-src\COPYING')) {
    if (Test-Path $file) { Copy-Item $file "$out\licenses\libvncserver.txt"; break }
}
$zip = "$out.zip"
Compress-Archive -Path $out -DestinationPath $zip -Force
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$zip.sha256", "$hash  $name.zip`n")
Get-ChildItem $out | Select-Object Name, Length | Format-Table -AutoSize | Out-Host
Write-Host "Done: $zip"
