#Requires -Version 7.0
# MoleHero tooling: handoff layer. Dot-sourced by tools/mh.psm1; do not import directly.
#
# 10-second cold-start snapshot for a new conversation or resume: git state,
# latest deliverables, runtime provenance, HANDOFF section 1 points and the
# latest log session one-liner. Read-only; every input degrades to empty/null.

function Get-MhHandoff {
    [CmdletBinding()]
    param([switch]$AsJson)
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest
    $root = $script:Repo

    function Hide-HandoffSecrets([string]$Text) {
        if ($null -eq $Text) { return $Text }
        [regex]::Replace($Text, '(?i)\b(mm\s*=\s*)[^&#\s"''<>]*', '$1[REDACTED]')
    }
    function ConvertTo-HandoffDouble($Value) {
        if ($null -eq $Value) { return $null }
        if ($Value -is [double] -or $Value -is [decimal] -or $Value -is [long] -or $Value -is [int]) { return [double]$Value }
        $d = 0.0
        if ([double]::TryParse([string]$Value, [Globalization.NumberStyles]::AllowLeadingSign -bor [Globalization.NumberStyles]::AllowDecimalPoint, [Globalization.CultureInfo]::InvariantCulture, [ref]$d)) { return $d }
        return $null
    }

    # --- git snapshot (never scans build/) ---
    $branch = $null; $headHash = $null; $headSubject = $null
    $upstream = $null; $ahead = $null; $behind = $null
    $dirtyByDir = [ordered]@{}; $dirtyTotal = 0
    Push-Location -LiteralPath $root
    try {
        try {
            $branchLine = @(& git.exe branch --show-current 2>$null)
            if ($branchLine.Count -and $branchLine[0]) { $branch = [string]$branchLine[0] }
        } catch { }
        try {
            $logLines = @(& git.exe log -1 '--pretty=format:%h %s' 2>$null)
            if ($logLines.Count -and $logLines[0]) {
                $parts = ([string]$logLines[0]) -split ' ', 2
                $headHash = $parts[0]
                if ($parts.Count -gt 1) { $headSubject = Hide-HandoffSecrets $parts[1] }
            }
        } catch { }
        if ($null -eq $branch) { $branch = if ($headHash) { 'detached@' + $headHash } else { 'unknown' } }
        try {
            $upLines = @(& git.exe rev-parse --abbrev-ref --symbolic-full-name '@{upstream}' 2>$null)
            if ($LASTEXITCODE -eq 0 -and $upLines.Count -and $upLines[0]) {
                $upstream = [string]$upLines[0]
                $counts = @(& git.exe rev-list --left-right --count 'HEAD...@{upstream}' 2>$null)
                if ($counts.Count -and $counts[0] -match '^\s*(\d+)\s+(\d+)\s*$') {
                    $ahead = [int]$Matches[1]; $behind = [int]$Matches[2]
                }
            }
        } catch { }
        try {
            $statusRows = @(& git.exe status --porcelain=v1 -- . ':(exclude)build' 2>$null)
            $seen = @{}
            foreach ($row in $statusRows) {
                if ($row.Length -lt 4) { continue }
                $entry = (([string]$row).Substring(3).Trim() -replace '^.* -> ', '').Trim('"')
                if (!$entry) { continue }
                $entry = $entry -replace '\\', '/'
                if ($entry -like 'build/*') { continue }
                if ($seen.ContainsKey($entry)) { continue }
                $seen[$entry] = $true
                $dirtyTotal++
                $top = if ($entry.Contains('/')) { $entry.Split('/')[0] } else { 'root' }
                if (!$dirtyByDir.Contains($top)) { $dirtyByDir[$top] = 0 }
                $dirtyByDir[$top]++
            }
        } catch { }
    } finally { Pop-Location }

    # --- ruffle engine repo snapshot (dual-repo; degrades to nulls) ---
    $ruffleRepo = $null; $ruffleBranch = $null; $ruffleHeadHash = $null; $ruffleDirtyTotal = $null
    try {
        $ruffleRepo = Get-MhRuffleRepo
        if (Test-Path -LiteralPath $ruffleRepo -PathType Container) {
            try { $rb = @(& git.exe -C $ruffleRepo branch --show-current 2>$null); if ($rb.Count -and $rb[0]) { $ruffleBranch = [string]$rb[0] } } catch { }
            try { $rh = @(& git.exe -C $ruffleRepo rev-parse --short=8 HEAD 2>$null); if ($LASTEXITCODE -eq 0 -and $rh.Count -and $rh[0]) { $ruffleHeadHash = ([string]$rh[0]).Trim() } } catch { }
            try { $rs = @(& git.exe -C $ruffleRepo status --porcelain=v1 -- . ':(exclude)build' 2>$null); if ($LASTEXITCODE -eq 0) { $ruffleDirtyTotal = @($rs | Where-Object { $_.Length -ge 4 }).Count } } catch { }
        }
    } catch { }

    # --- latest deliverables (metadata only; never launched, never hashed) ---
    $deliverDir = 'D:\new-molehero\Client'
    $deliverItems = @()
    if (Test-Path -LiteralPath $deliverDir -PathType Container) {
        try {
            $deliverItems = @(Get-ChildItem -LiteralPath $deliverDir -Filter 'molehero-*.exe' -File -ErrorAction Stop |
                Where-Object { $_.Name -match '^molehero-(opt|feat)-.*\.exe$' } |
                Sort-Object LastWriteTime -Descending | Select-Object -First 3 |
                ForEach-Object {
                    [pscustomobject]@{
                        name = Hide-HandoffSecrets $_.Name
                        bytes = [long]$_.Length
                        modified = $_.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss')
                    }
                })
        } catch { $deliverItems = @() }
    }

    # --- runtime provenance (latest runtime/native/*/provenance.json) ---
    $provenance = $null
    try {
        $provRoot = Join-Path $root 'runtime/native'
        if (Test-Path -LiteralPath $provRoot -PathType Container) {
            $provFiles = @(Get-ChildItem -LiteralPath $provRoot -Directory -ErrorAction Stop |
                ForEach-Object { Join-Path $_.FullName 'provenance.json' } |
                Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
                Sort-Object { [IO.File]::GetLastWriteTimeUtc($_) } -Descending)
            if ($provFiles.Count) {
                $provData = [IO.File]::ReadAllText($provFiles[0]) | ConvertFrom-Json
                $provSha = Get-MhProp $provData 'runtime_sha256'
                $provShort = $null
                if ($provSha) { $provShaText = [string]$provSha; $provShort = if ($provShaText.Length -gt 12) { $provShaText.Substring(0, 12) } else { $provShaText } }
                $provenance = [pscustomobject]@{
                    dir = Split-Path -Leaf (Split-Path -Parent $provFiles[0])
                    recipe_commit = Get-MhProp $provData 'recipe_commit'
                    source_dirty = Get-MhProp $provData 'source_dirty'
                    built_at = (Get-MhProp $provData 'built_at_utc') ?? (Get-MhProp $provData 'built_at')
                    runtime_sha256_short = $provShort
                }
            }
        }
    } catch { $provenance = $null }

    # --- fixed shared cache readiness (metadata only) ---
    $cacheStatus = [ordered]@{}
    try {
        $cacheChecks = @(
            @('cargo_home', (Join-Path $root 'build/ruffle-cargo-home')),
            @('cargo_target', (Join-Path $root 'build/ruffle-final-fresh-check')),
            @('cmake_build', (Join-Path $root 'build/desktop-de2bf33f')),
            @('rustup_pool', $(if ($env:TEMP) { Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6/rustup' } else { '' }))
        )
        foreach ($c in $cacheChecks) { $cacheStatus[$c[0]] = [bool]($c[1] -and (Test-Path -LiteralPath $c[1] -PathType Container)) }
    } catch { $cacheStatus = [ordered]@{} }

    # --- HANDOFF.md section 1 bullet points (max 10) ---
    $handoffPoints = @()
    try {
        $handoffPath = Join-Path $root 'docs/HANDOFF.md'
        if (Test-Path -LiteralPath $handoffPath -PathType Leaf) {
            $inSection = $false
            foreach ($line in [IO.File]::ReadLines($handoffPath)) {
                if ($line -match '^##\s+1\.') { $inSection = $true; continue }
                if ($inSection -and $line -match '^##\s+') { break }
                if ($inSection -and $line -match '^\s*-\s+\*\*') {
                    $handoffPoints += Hide-HandoffSecrets $line.Trim()
                    if ($handoffPoints.Count -ge 10) { break }
                }
            }
        }
    } catch { $handoffPoints = @() }

    # --- latest log session one-liner (best effort) ---
    $latestSession = $null
    try {
        $sessJson = Get-MhLogs -Json -Session 1
        $sessList = @($sessJson | ConvertFrom-Json)
        if ($sessList.Count) {
            $sess = $sessList[$sessList.Count - 1]
            $sessMem = Get-MhProp $sess 'memory'
            $memArr = if ($null -eq $sessMem) { @() } else { @($sessMem) }
            $firstFields = if ($memArr.Count) { Get-MhProp $memArr[0] 'fields' } else { $null }
            $lastFields = if ($memArr.Count) { Get-MhProp $memArr[$memArr.Count - 1] 'fields' } else { $null }
            $dur = $null
            $sStart = Get-MhProp $sess 'start'; $sEnd = Get-MhProp $sess 'end'
            if ($sStart -and $sEnd) {
                try { $dur = [math]::Round(([DateTimeOffset]$sEnd - [DateTimeOffset]$sStart).TotalSeconds, 1) } catch { $dur = $null }
            }
            $gbObj = Get-MhProp $sess 'graphics_backend'
            $gbText = $null
            if ($gbObj) {
                $gbText = (Get-MhProp $gbObj 'api') ?? (Get-MhProp $gbObj 'preferred') ?? (Get-MhProp $gbObj 'fallback') ?? (Get-MhProp $gbObj 'surface_format')
                if ($gbText) { $gbText = Hide-HandoffSecrets ([string]$gbText) }
            }
            $shaFull = [string](Get-MhProp $sess 'runtime_sha256')
            $latestSession = [pscustomobject]@{
                duration_seconds = $dur
                exit_code = Get-MhProp $sess 'exit_code'
                runtime_sha256_short = if ($shaFull.Length -gt 12) { $shaFull.Substring(0, 12) } else { $shaFull }
                graphics_backend = $gbText
                panic_count = Get-MhProp $sess 'panic_count'
                private_first_mib = ConvertTo-HandoffDouble (Get-MhProp $firstFields 'proc_private_mib')
                private_last_mib = ConvertTo-HandoffDouble (Get-MhProp $lastFields 'proc_private_mib')
                ws_first_mib = ConvertTo-HandoffDouble (Get-MhProp $firstFields 'proc_ws_mib')
                ws_last_mib = ConvertTo-HandoffDouble (Get-MhProp $lastFields 'proc_ws_mib')
            }
        }
    } catch { $latestSession = $null }

    $result = [pscustomobject]@{
        branch = $branch
        head_hash = $headHash
        head_subject = $headSubject
        upstream = $upstream
        ahead = $ahead
        behind = $behind
        dirty_total = $dirtyTotal
        dirty_by_dir = $dirtyByDir
        ruffle_repo = [pscustomobject]@{ path = $ruffleRepo; branch = $ruffleBranch; head_hash = $ruffleHeadHash; dirty_total = $ruffleDirtyTotal }
        deliverables = [pscustomobject]@{ dir = $deliverDir; items = @($deliverItems) }
        provenance = $provenance
        caches = $cacheStatus
        handoff_points = @($handoffPoints)
        latest_session = $latestSession
    }
    if ($AsJson) { $result | ConvertTo-Json -Depth 6; return }

    $textDash = { param($v) if ($null -eq $v -or [string]$v -eq '') { '—' } else { [string]$v } }
    $headLine = ('{0} {1}' -f (& $textDash $headHash), (& $textDash $headSubject))
    if ($headLine.Length -gt 110) { $headLine = $headLine.Substring(0, 110) }
    Write-Output ('branch={0} head={1} ahead={2} behind={3} upstream={4}' -f $branch, $headLine, (& $textDash $ahead), (& $textDash $behind), (& $textDash $upstream))
    $dirtyParts = @($dirtyByDir.GetEnumerator() | ForEach-Object { '{0}={1}' -f $_.Key, $_.Value })
    Write-Output ('dirty={0} ({1})' -f $dirtyTotal, ($dirtyParts -join ', '))
    Write-Output ('ruffle_repo={0} branch={1} head={2} dirty={3}' -f (& $textDash $ruffleRepo), (& $textDash $ruffleBranch), (& $textDash $ruffleHeadHash), (& $textDash $ruffleDirtyTotal))
    Write-Output ('deliverables ({0}):' -f $deliverDir)
    if ($deliverItems.Count) {
        foreach ($it in $deliverItems) { Write-Output ('  {0} {1} bytes {2}' -f $it.name, $it.bytes, $it.modified) }
    } else { Write-Output '  none' }
    if ($provenance) {
        Write-Output ('provenance: {0} commit={1} dirty={2} built={3} sha={4}' -f $provenance.dir, (& $textDash $provenance.recipe_commit), (& $textDash $provenance.source_dirty), (& $textDash $provenance.built_at), (& $textDash $provenance.runtime_sha256_short))
    } else { Write-Output 'provenance: none' }
    if ($cacheStatus.Count) {
        $cacheParts = @($cacheStatus.GetEnumerator() | ForEach-Object { '{0}={1}' -f $_.Key, $(if ($_.Value) { 'ok' } else { 'missing' }) })
        Write-Output ('caches: ' + ($cacheParts -join ' '))
    }
    Write-Output 'quick: mh.ps1 handoff | mh.ps1 test -HostTests | mh.ps1 test -Changed | mh.ps1 deliver -RunTests | mh.ps1 gc'
    Write-Output 'handoff (§1):'
    if ($handoffPoints.Count) {
        foreach ($pt in $handoffPoints) {
            $short = if ($pt.Length -gt 160) { $pt.Substring(0, 160) } else { $pt }
            Write-Output ('  ' + $short)
        }
    } else { Write-Output '  none' }
    if ($latestSession) {
        Write-Output ('latest session: dur={0}s exit={1} sha={2} backend={3} panic={4} private={5}->{6} ws={7}->{8}' -f (& $textDash $latestSession.duration_seconds), (& $textDash $latestSession.exit_code), (& $textDash $latestSession.runtime_sha256_short), (& $textDash $latestSession.graphics_backend), (& $textDash $latestSession.panic_count), (& $textDash $latestSession.private_first_mib), (& $textDash $latestSession.private_last_mib), (& $textDash $latestSession.ws_first_mib), (& $textDash $latestSession.ws_last_mib))
    } else { Write-Output 'latest session: none' }
}
