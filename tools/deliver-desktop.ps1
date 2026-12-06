#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$RunId = '',
    [string]$Commit = '',
    [string]$DeliverName = '',
    [string]$ClientDir = 'D:\new-molehero\Client',
    [switch]$SkipTests,
    [switch]$KeepOldRuntimes
)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$rtRoot = Join-Path $repo 'runtime/native'

if ($RunId) {
    $p = @{ RunId = $RunId }; if ($Commit) { $p.Commit = $Commit }
    $inst = & (Join-Path $PSScriptRoot 'install-actions-build.ps1') @p
    $Commit = $inst.RecipeCommit
} elseif (-not $Commit) {
    $dirs = @(Get-ChildItem -LiteralPath $rtRoot -Directory | Where-Object { $_.Name -match '^[0-9a-f]{40}$' } | Sort-Object LastWriteTimeUtc -Descending)
    if ($dirs.Count -ne 1) { throw "Specify -Commit or -RunId (found $($dirs.Count) runtimes in $rtRoot)." }
    $Commit = $dirs[0].Name
}

if (-not $SkipTests) {
    & (Join-Path $repo 'launcher/client/tests/run-shell-paths-test.ps1'); if ($LASTEXITCODE -ne 0) { throw 'shell_paths_test failed' }
    & (Join-Path $repo 'launcher/client/tests/run-webview2-fixture.ps1'); if ($LASTEXITCODE -ne 0) { throw 'webview2_fixture failed' }
}

$rtExe = Join-Path $rtRoot "$Commit/ruffle-molehero-native-v0.8.0-win64.exe"
$rtSha = (Get-FileHash -LiteralPath $rtExe -Algorithm SHA256).Hash.ToLowerInvariant()
$buildDir = Join-Path $repo 'build/desktop-f2c86bd1-01'
$wv2Sdk = (Resolve-Path (Join-Path $repo 'tools/dependencies/webview2-1.0.3595.46')).Path
$cmake = if (Get-Command cmake.exe -ErrorAction SilentlyContinue) { 'cmake.exe' } else {
    $pf86 = [Environment]::GetFolderPath('ProgramFilesX86')
    $vs = (& (Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe') -latest -products * -version '[17.1,18.0)' -property installationPath | Select-Object -First 1).Trim()
    Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
}
$rtSlash = $rtExe -replace '\\', '/'; $wv2Slash = $wv2Sdk -replace '\\', '/'
& $cmake -S (Join-Path $repo 'launcher/client') -B $buildDir -G 'Visual Studio 17 2022' -A x64 "-DMOLEHERO_RUFFLE_EXE=$rtSlash" "-DMOLEHERO_RUFFLE_SHA=$rtSha" "-DMOLEHERO_WEBVIEW2_SDK=$wv2Slash"
if ($LASTEXITCODE -ne 0) { throw 'cmake configure failed' }
& $cmake --build $buildDir --config Release --target MoleHeroDesktop
if ($LASTEXITCODE -ne 0) { throw 'cmake build failed' }

$builtExe = Join-Path $buildDir 'Release/MoleHeroDesktop.exe'
& (Join-Path $PSScriptRoot 'verify-embedded-resources.ps1') -Exe $builtExe -RuntimeExe $rtExe -RuntimeLicense (Join-Path $repo 'launcher/client/RUFFLE-LICENSE.md') -UiHtml (Join-Path $repo 'launcher/client/ui/index.html') -WebLicense (Join-Path $wv2Sdk 'LICENSE.txt') -WebNotice (Join-Path $wv2Sdk 'NOTICE.txt')

$builtSha = (Get-FileHash -LiteralPath $builtExe -Algorithm SHA256).Hash.ToLowerInvariant()
$artDir = Join-Path $repo 'artifacts'; [void][IO.Directory]::CreateDirectory($artDir)
$artExe = Join-Path $artDir 'MoleHeroDesktop.exe'; [IO.File]::Copy($builtExe, $artExe, $true)
if ((Get-FileHash -LiteralPath $artExe -Algorithm SHA256).Hash.ToLowerInvariant() -cne $builtSha) { throw 'artifacts copy SHA mismatch' }

$delivered = $null
if ($DeliverName) {
    $delivered = Join-Path $ClientDir (($DeliverName -replace '\.exe$', '') + '.exe')
    if (Test-Path -LiteralPath $delivered) { throw "Delivery target already exists: $delivered" }
    [IO.File]::Copy($builtExe, $delivered, $false)
    if ((Get-FileHash -LiteralPath $delivered -Algorithm SHA256).Hash.ToLowerInvariant() -cne $builtSha) { throw 'Delivered EXE SHA mismatch' }
}

$baseline = Join-Path $repo 'docs/audit-data/desktop-client-input-baseline.tsv'
if (Test-Path -LiteralPath $baseline -PathType Leaf) {
    $rows = @(Import-Csv -LiteralPath $baseline -Delimiter ([string][char]9))
    foreach ($r in $rows) {
        $p = Join-Path $ClientDir $r.relative_path
        if ((Get-Item -LiteralPath $p).Length -ne [long]$r.size_bytes -or (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() -cne $r.sha256.ToLowerInvariant()) {
            throw "Game baseline mismatch: $($r.relative_path)"
        }
    }
    Write-Output "BASELINE_VERIFIED=$($rows.Count)/$($rows.Count)"
}

if (-not $KeepOldRuntimes) {
    Get-ChildItem -LiteralPath $rtRoot -Directory | Where-Object { $_.Name -match '^[0-9a-f]{40}$' -and $_.Name -cne $Commit } | ForEach-Object {
        Remove-Item -LiteralPath $_.FullName -Recurse -Force; Write-Output "REMOVED_OLD_RUNTIME=$($_.Name)"
    }
}
[pscustomobject]@{ Commit=$Commit; RuntimeSha256=$rtSha; ExeBytes=(Get-Item -LiteralPath $builtExe).Length; ExeSha256=$builtSha; Artifact=$artExe; Delivered=$delivered }
