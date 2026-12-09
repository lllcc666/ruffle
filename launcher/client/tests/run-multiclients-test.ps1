#Requires -Version 7.0
# Compiles and runs the MultiClients protocol test. Artifacts live in
# build/fixture-multiclients (must not already exist) and are removed at the end.
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$fixture = Join-Path $repo 'build\fixture-multiclients'
if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }  # self-heal interrupted runs
if ($env:MH_HOST_CL -and $env:INCLUDE -and $env:LIB -and (Test-Path -LiteralPath $env:MH_HOST_CL -PathType Leaf)) {
    $cl = $env:MH_HOST_CL
} else {
$pf86 = [Environment]::GetFolderPath('ProgramFilesX86')
$vs = (& (Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe') -latest -products * -version '[17.1,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1).Trim()
$vc = (Get-ChildItem -LiteralPath (Join-Path $vs 'VC\Tools\MSVC') -Directory | Sort-Object Name -Descending | Select-Object -First 1).FullName
$sdkRoot = Join-Path $pf86 'Windows Kits\10'
$sdkVer = (Get-ChildItem -LiteralPath (Join-Path $sdkRoot 'Include') -Directory | Where-Object { Test-Path (Join-Path $_.FullName 'um\windows.h') } | Sort-Object Name -Descending | Select-Object -First 1).Name
$env:INCLUDE = "$vc\include;$sdkRoot\Include\$sdkVer\ucrt;$sdkRoot\Include\$sdkVer\um;$sdkRoot\Include\$sdkVer\shared"
$env:LIB = "$vc\lib\x64;$sdkRoot\Lib\$sdkVer\ucrt\x64;$sdkRoot\Lib\$sdkVer\um\x64"
$cl = Join-Path $vc 'bin\Hostx64\x64\cl.exe'
}
New-Item -ItemType Directory -Force $fixture | Out-Null
try {
    & $cl /nologo /MT /std:c++20 /EHsc /W4 /permissive- /utf-8 /DUNICODE (Join-Path $PSScriptRoot 'shell_multiclients_test.cpp') /Fo"$fixture\" /Fe"$fixture\shell_multiclients_test.exe" /link ws2_32.lib iphlpapi.lib shell32.lib ole32.lib uuid.lib
    if ($LASTEXITCODE -ne 0) { throw 'multiclients test compile failed' }
    & (Join-Path $fixture 'shell_multiclients_test.exe')
    if ($LASTEXITCODE -ne 0) { throw 'multiclients test failed' }
} finally {
    Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
}
