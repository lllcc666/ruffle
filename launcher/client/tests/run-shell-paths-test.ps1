#Requires -Version 7.0
[CmdletBinding()]
param([string]$DevShell = '')
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$fixture = Join-Path $repo 'build/fixture-shell-paths'
if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }  # self-heal interrupted runs
[void][IO.Directory]::CreateDirectory($fixture)
try {
    $cl = 'cl.exe'
    $envReady = [bool]$env:INCLUDE -and [bool]$env:LIB
    if (-not $DevShell -and $env:MH_HOST_CL -and $envReady) {
        $cl = $env:MH_HOST_CL
    } elseif (-not $DevShell -and -not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
        $pf86 = [Environment]::GetFolderPath('ProgramFilesX86')
        $vs = (& (Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe') -latest -products * -version '[17.1,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1).Trim()
        $vc = (Get-ChildItem -LiteralPath (Join-Path $vs 'VC\Tools\MSVC') -Directory | Sort-Object Name -Descending | Select-Object -First 1).FullName
        $sdkRoot = Join-Path $pf86 'Windows Kits\10'
        $sdkVer = (Get-ChildItem -LiteralPath (Join-Path $sdkRoot 'Include') -Directory | Where-Object { Test-Path (Join-Path $_.FullName 'um\windows.h') } | Sort-Object Name -Descending | Select-Object -First 1).Name
        $cl = Join-Path $vc 'bin\Hostx64\x64\cl.exe'
        $env:INCLUDE = "$vc\include;$sdkRoot\Include\$sdkVer\ucrt;$sdkRoot\Include\$sdkVer\um;$sdkRoot\Include\$sdkVer\shared;$sdkRoot\Include\$sdkVer\winrt"
        $env:LIB = "$vc\lib\x64;$sdkRoot\Lib\$sdkVer\ucrt\x64;$sdkRoot\Lib\$sdkVer\um\x64"
    } elseif ($DevShell) { & $DevShell -Arch amd64 -HostArch amd64 -SkipAutomaticLocation }
    $exe = Join-Path $fixture 'shell_paths_test.exe'; $obj = Join-Path $fixture 'shell_paths_test.obj'
    & $cl /nologo /MT /std:c++20 /EHsc /W4 /utf-8 /DUNICODE /D_UNICODE "/Fe$exe" "/Fo$obj" (Join-Path $repo 'launcher/client/tests/shell_paths_test.cpp')
    if ($LASTEXITCODE -ne 0) { throw "Test compilation failed: $LASTEXITCODE" }
    $linkRoot = Join-Path $fixture 'junction'; $linkGame = Join-Path $linkRoot 'game'; $linkState = Join-Path $linkRoot 'state'
    [void][IO.Directory]::CreateDirectory($linkGame); [void][IO.Directory]::CreateDirectory($linkState)
    [void](New-Item -ItemType Junction -Path (Join-Path $linkState 'webview2') -Target $linkGame)
    & $exe (Join-Path $fixture 'run') $linkRoot
    if ($LASTEXITCODE -ne 0) { throw "Path isolation test failed: $LASTEXITCODE" }
} finally { Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction Stop }
