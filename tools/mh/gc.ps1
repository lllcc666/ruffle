#Requires -Version 7.0
# MoleHero tooling: gc layer.
#
# Whitelisted, preview-by-default cleanup. Every delete target is matched
# against an explicit allow rule, and anything that looks like a save file, a
# shared object store, or the shared Rust toolchain pool is refused outright.

function Test-MhGcProtected([string]$Path, [string]$TempDir = $env:TEMP) {
    if (!$Path) { return $true }
    $full = [IO.Path]::GetFullPath($Path)
    # Fails closed: any path component that names a save store or the shared
    # toolchain pool is refused, regardless of which root it sits under.
    if ((Split-Path -Leaf $full) -like 'ruffle-pool-*') { return $true }
    foreach ($segment in ($full -split '[\\/]')) {
        if ($segment -in @('saves', 'SharedObjects', 'config', 'views')) { return $true }
    }
    return $false
}

function Get-MhGcPathBytes([string]$Path) {
    if (!(Test-Path -LiteralPath $Path)) { return [int64]0 }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer) {
        $files = @(Get-ChildItem -LiteralPath $Path -Recurse -File -Force -ErrorAction SilentlyContinue)
        if (!$files.Count) { return [int64]0 }
        return [int64](($files | Measure-Object -Property Length -Sum).Sum)
    }
    return [int64]$item.Length
}

function Get-MhGcPlan {
    [CmdletBinding()]
    param(
        [string]$ClientDir = 'D:\new-molehero\Client',
        [string]$MoleHeroRoot = (Join-Path $env:LOCALAPPDATA 'MoleHeroRuffle'),
        [string]$TempDir = $env:TEMP,
        [int]$KeepExes = 2,
        [string[]]$PinExe = @(),
        [switch]$RotateLogs,
        [datetime]$Now = (Get-Date)
    )
    $items = [Collections.Generic.List[object]]::new()
    $stamp = $Now.ToString('yyyyMMdd-HHmmss')
    $month = $Now.ToString('yyyy-MM')

    # 1) Verification EXEs: molehero-opt-* and molehero-feat-* directly in ClientDir.
    if (Test-Path -LiteralPath $ClientDir) {
        $exes = @(Get-ChildItem -LiteralPath $ClientDir -File -Filter '*.exe' -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^molehero-(opt|feat)-.*\.exe$' })
        $keep = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        foreach ($name in $PinExe) { if ($name) { [void]$keep.Add($name) } }
        # Pinned builds never consume one of the -KeepExes slots.
        $candidates = @($exes | Where-Object { !$keep.Contains($_.Name) } | Sort-Object LastWriteTime -Descending)
        foreach ($e in ($candidates | Select-Object -First ([Math]::Max(0, $KeepExes)))) { [void]$keep.Add($e.Name) }
        foreach ($e in $exes) {
            $pinned = $PinExe -contains $e.Name
            if ($keep.Contains($e.Name)) {
                $items.Add([pscustomobject]@{ Kind = 'Exe'; Action = 'Keep'; Path = $e.FullName; Bytes = $e.Length; Reason = $(if ($pinned) { 'pinned' } else { 'newest build' }) })
            } else {
                $items.Add([pscustomobject]@{ Kind = 'Exe'; Action = 'Delete'; Path = $e.FullName; Bytes = $e.Length; Reason = 'superseded verification build' })
            }
        }
    }

    # 2) Discardable app state. Never saves/SharedObjects/config/views.
    foreach ($name in @('CustomUI', 'cache\log')) {
        $path = Join-Path $MoleHeroRoot $name
        if (Test-Path -LiteralPath $path) {
            $items.Add([pscustomobject]@{ Kind = 'AppState'; Action = 'Delete'; Path = $path; Bytes = (Get-MhGcPathBytes $path); Reason = 'stale cache/ui leftovers' })
        }
    }

    # 3) Panic log archive (17 legacy noise lines) and optional ruffle.log rotation.
    $logRoot = Join-Path $MoleHeroRoot 'Desktop/cache/log'
    $archive = Join-Path $logRoot "archive/$month"
    $panic = Join-Path $logRoot 'runtime-panic.log'
    if ((Test-Path -LiteralPath $panic -PathType Leaf) -and (Get-Item -LiteralPath $panic).Length -gt 0) {
        $items.Add([pscustomobject]@{ Kind = 'Log'; Action = 'Archive'; Path = $panic; Bytes = (Get-Item -LiteralPath $panic).Length; Reason = "move to $archive/runtime-panic-$stamp.log" })
    }
    if ($RotateLogs) {
        $current = Join-Path $logRoot 'ruffle.log'
        if (Test-Path -LiteralPath $current -PathType Leaf) {
            $items.Add([pscustomobject]@{ Kind = 'Log'; Action = 'Archive'; Path = $current; Bytes = (Get-Item -LiteralPath $current).Length; Reason = "rotate to $archive/ruffle-$stamp.log" })
        }
    }

    # 4) Temp whitelist: mh-* logs, mh-recon, and magpie-agy-* older than today.
    if (Test-Path -LiteralPath $TempDir) {
        foreach ($f in @(Get-ChildItem -LiteralPath $TempDir -File -Filter 'mh-*.log' -ErrorAction SilentlyContinue)) {
            $items.Add([pscustomobject]@{ Kind = 'Temp'; Action = 'Delete'; Path = $f.FullName; Bytes = $f.Length; Reason = 'tooling log' })
        }
        foreach ($f in @(Get-ChildItem -LiteralPath $TempDir -Force -ErrorAction SilentlyContinue | Where-Object { $_.Name -like 'mh-recon*' })) {
            $items.Add([pscustomobject]@{ Kind = 'Temp'; Action = 'Delete'; Path = $f.FullName; Bytes = (Get-MhGcPathBytes $f.FullName); Reason = 'recon leftovers' })
        }
        foreach ($d in @(Get-ChildItem -LiteralPath $TempDir -Directory -Filter 'magpie-agy-*' -Force -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime.Date -lt $Now.Date })) {
            $items.Add([pscustomobject]@{ Kind = 'Temp'; Action = 'Delete'; Path = $d.FullName; Bytes = (Get-MhGcPathBytes $d.FullName); Reason = 'stale agent scratch dir (older than today)' })
        }
    }

    # 5) Stale interrupted test fixtures under build/fixture-* (older than a day).
    $repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
    $fixtureBuildRoot = Join-Path $repoRoot 'build'
    if (Test-Path -LiteralPath $fixtureBuildRoot) {
        foreach ($d in @(Get-ChildItem -LiteralPath $fixtureBuildRoot -Directory -Filter 'fixture-*' -Force -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -lt $Now.AddDays(-1) })) {
            $items.Add([pscustomobject]@{ Kind = 'Fixture'; Action = 'Delete'; Path = $d.FullName; Bytes = (Get-MhGcPathBytes $d.FullName); Reason = 'stale test fixture (older than 1 day)' })
        }
    }

    # 6) Tooling text logs in TEMP: mh-*.txt and opencode/*.log older than today.
    if (Test-Path -LiteralPath $TempDir) {
        foreach ($f in @(Get-ChildItem -LiteralPath $TempDir -File -Filter 'mh-*.txt' -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime.Date -lt $Now.Date })) {
            $items.Add([pscustomobject]@{ Kind = 'Temp'; Action = 'Delete'; Path = $f.FullName; Bytes = $f.Length; Reason = 'tooling text log (older than today)' })
        }
        $opencodeDir = Join-Path $TempDir 'opencode'
        if (Test-Path -LiteralPath $opencodeDir) {
            foreach ($f in @(Get-ChildItem -LiteralPath $opencodeDir -File -Filter '*.log' -ErrorAction SilentlyContinue |
                Where-Object { $_.LastWriteTime.Date -lt $Now.Date })) {
                $items.Add([pscustomobject]@{ Kind = 'Temp'; Action = 'Delete'; Path = $f.FullName; Bytes = $f.Length; Reason = 'opencode log (older than today)' })
            }
        }
    }

    # 7) Mis-created %SystemDrive% directory at repo root (literal name match, empty only).
    $sysDriveDir = Join-Path $repoRoot '%SystemDrive%'
    if (Test-Path -LiteralPath $sysDriveDir) {
        $strayChildren = @(Get-ChildItem -LiteralPath $sysDriveDir -Force -ErrorAction SilentlyContinue)
        if (!$strayChildren.Count) {
            $items.Add([pscustomobject]@{ Kind = 'StrayDir'; Action = 'Delete'; Path = $sysDriveDir; Bytes = (Get-MhGcPathBytes $sysDriveDir); Reason = 'mis-created empty %SystemDrive% dir at repo root' })
        }
    }

    foreach ($item in $items) {
        if ($item.Action -eq 'Delete' -and (Test-MhGcProtected -Path $item.Path -TempDir $TempDir)) {
            throw "Refusing protected path: $($item.Path)"
        }
    }
    return $items.ToArray()
}

function Invoke-MhGc {
    [CmdletBinding()]
    param(
        [Alias('Keep')][int]$KeepExes = 2,
        [string[]]$PinExe = @(),
        [switch]$RotateLogs,
        [switch]$Apply,
        [switch]$WhatIf,
        [string]$ClientDir = 'D:\new-molehero\Client',
        [string]$MoleHeroRoot = (Join-Path $env:LOCALAPPDATA 'MoleHeroRuffle'),
        [string]$TempDir = $env:TEMP
    )
    $plan = Get-MhGcPlan -ClientDir $ClientDir -MoleHeroRoot $MoleHeroRoot -TempDir $TempDir -KeepExes $KeepExes -PinExe $PinExe -RotateLogs:$RotateLogs
    $delete = @($plan | Where-Object { $_.Action -eq 'Delete' })
    $archive = @($plan | Where-Object { $_.Action -eq 'Archive' })
    $keep = @($plan | Where-Object { $_.Action -eq 'Keep' })
    $freed = [int64]0
    if ($delete.Count) { $freed = [int64](($delete | Measure-Object -Property Bytes -Sum).Sum) }
    Write-Output ("GC plan: delete={0} archive={1} keep={2} reclaimable={3:N1} MiB" -f $delete.Count, $archive.Count, $keep.Count, ($freed / 1MB))
    foreach ($k in $keep) { Write-Output ("  keep    [{0}] {1} ({2})" -f $k.Kind, $k.Path, $k.Reason) }
    foreach ($a in $archive) { Write-Output ("  archive [{0}] {1} -> {2}" -f $a.Kind, $a.Path, $a.Reason) }
    foreach ($d in $delete) { Write-Output ("  delete  [{0}] {1} ({2:N1} MiB) {3}" -f $d.Kind, $d.Path, ($d.Bytes / 1MB), $d.Reason) }
    if (!$Apply) {
        Write-Output 'Preview only. Re-run with -Apply to execute.'
        return
    }
    $failures = 0
    foreach ($d in $delete) {
        try { Remove-Item -LiteralPath $d.Path -Recurse -Force -ErrorAction Stop }
        catch { $failures++; Write-Output ("  FAILED  " + $d.Path + " :: " + $_.Exception.Message) }
    }
    foreach ($a in $archive) {
        try {
            $targetDir = Split-Path -Parent ($a.Reason -replace '^move to ', '' -replace '^rotate to ', '')
            $targetName = Split-Path -Leaf ($a.Reason -replace '^move to ', '' -replace '^rotate to ', '')
            if (!(Test-Path -LiteralPath $targetDir)) { New-Item -ItemType Directory -Path $targetDir -Force | Out-Null }
            Move-Item -LiteralPath $a.Path -Destination (Join-Path $targetDir $targetName) -Force -ErrorAction Stop
        } catch { $failures++; Write-Output ("  FAILED  " + $a.Path + " :: " + $_.Exception.Message) }
    }
    Write-Output ("Applied. reclaimed={0:N1} MiB failures={1}" -f ($freed / 1MB), $failures)
}
