#Requires -Version 7.0
<#
.SYNOPSIS
Applies all MoleHero Ruffle patches in the fixed scratch tree and runs local cargo check/test
using the shared offline Cargo home and target cache, then cleans up the extracted source.
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [string[]]$Packages = @('ruffle_core', 'ruffle_render_wgpu'),
    [switch]$Test,
    [string]$TestFilter = '',
    [switch]$NoOffline,
    [switch]$KeepSource
)

$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$patchWork = Join-Path $repoRoot 'build/ruffle-patch-check'
$srcRoot = Join-Path $patchWork 'source/ruffle-cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$rustBin = 'D:\Rust\.cargo\bin'
$rustupHome = Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6\rustup'
$cargoHome = Join-Path $repoRoot 'build/ruffle-cargo-home'
$targetDir = Join-Path $repoRoot 'build/ruffle-final-fresh-check'

if (-not (Test-Path -LiteralPath (Join-Path $rustBin 'cargo.exe') -PathType Leaf)) {
    throw "Missing cargo.exe under $rustBin"
}
if (-not (Test-Path -LiteralPath $rustupHome -PathType Container)) {
    throw "Missing local Rust toolchain under $rustupHome"
}
if ($Packages.Count -eq 0) {
    throw 'Specify at least one Cargo package.'
}

$ok = $false
try {
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'validate-ruffle-patches.ps1') -KeepSource
    if ($LASTEXITCODE -ne 0) { throw "validate-ruffle-patches.ps1 failed: $LASTEXITCODE" }
    if (-not (Test-Path -LiteralPath $srcRoot -PathType Container)) {
        throw "Expected patched source tree missing: $srcRoot"
    }

    $env:RUSTUP_HOME = $rustupHome
    $env:CARGO_HOME = $cargoHome
    $env:CARGO_TARGET_DIR = $targetDir
    $env:PATH = "$rustBin;$env:PATH"

    $cargoArgs = [Collections.Generic.List[string]]::new()
    $cargoArgs.Add($(if ($Test) { 'test' } else { 'check' }))
    if (-not $NoOffline) { $cargoArgs.Add('--offline') }
    $cargoArgs.Add('--locked')
    foreach ($pkg in ($Packages | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })) {
        $cargoArgs.Add('-p')
        $cargoArgs.Add($pkg)
    }
    if ($Test -and -not [string]::IsNullOrWhiteSpace($TestFilter)) {
        $cargoArgs.Add($TestFilter)
    }

    Push-Location -LiteralPath $srcRoot
    try {
        & (Join-Path $rustBin 'cargo.exe') @($cargoArgs.ToArray())
        if ($LASTEXITCODE -ne 0) { throw "cargo $($cargoArgs[0]) failed: $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    $ok = $true
} finally {
    if ((-not $KeepSource -or -not $ok) -and (Test-Path -LiteralPath $patchWork)) {
        & cmd.exe /c rd /s /q "$patchWork" 2>$null
        if (Test-Path -LiteralPath $patchWork) {
            Remove-Item -LiteralPath $patchWork -Recurse -Force -ErrorAction Continue
        }
    }
}
