#Requires -Version 7.0
[CmdletBinding()]
param([string]$DevShell = '')
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../../..')).Path
$fixture = Join-Path $repo 'build/fixture-webview2'
if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }  # self-heal interrupted runs
[void][IO.Directory]::CreateDirectory($fixture)
$oldProfile = [Environment]::GetEnvironmentVariable('WEBVIEW2_USER_DATA_FOLDER', 'Process')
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
    $sdk = Join-Path $repo 'tools/dependencies/webview2-1.0.3595.46/build/native'
    $exe = Join-Path $fixture 'fixture.exe'; $obj = Join-Path $fixture 'fixture.obj'; $output = Join-Path $fixture 'run'
    & $cl /nologo /MT /std:c++20 /EHsc /W4 /utf-8 /DUNICODE /D_UNICODE "/I$(Join-Path $sdk 'include')" "/Fe$exe" "/Fo$obj" (Join-Path $repo 'launcher/client/tests/webview2_navigation_fixture.cpp') /link /SUBSYSTEM:WINDOWS (Join-Path $sdk 'x64/WebView2LoaderStatic.lib') version.lib advapi32.lib ole32.lib shell32.lib shlwapi.lib uuid.lib user32.lib ntdll.lib
    if ($LASTEXITCODE -ne 0) { throw "Fixture compilation failed: $LASTEXITCODE" }
    $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $fixture 'unexpected-profile'
    $proc = Start-Process -FilePath $exe -ArgumentList ('"' + $output + '"') -WorkingDirectory $repo -WindowStyle Hidden -PassThru -Wait
    if (Test-Path -LiteralPath (Join-Path $output 'fixture.log')) { Get-Content -LiteralPath (Join-Path $output 'fixture.log') -Encoding Unicode }
    if ($proc.ExitCode -ne 0) { throw "Fixture failed: $($proc.ExitCode)" }
    if (Test-Path -LiteralPath $env:WEBVIEW2_USER_DATA_FOLDER) { throw 'Inherited profile path was used.' }
} finally {
    [Environment]::SetEnvironmentVariable('WEBVIEW2_USER_DATA_FOLDER', $oldProfile, 'Process')
    Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction Stop
}
