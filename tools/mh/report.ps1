#Requires -Version 7.0
# MoleHero tooling: report layer.
#
# One command that turns a实机 session into a comparable record: full-window and
# equal-length startup-window frame diagnostics, memory slope, slow-frame field
# totals, and AVM2 hotspot aggregation. Pure read-only analysis.

function Get-MhPerfScript([string]$Name) {
    $path = Join-Path $script:Repo "tools/perf/$Name"
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing perf script: $path" }
    return $path
}

function Get-MhRuffleLogPath {
    foreach ($candidate in @(
            (Join-Path $env:LOCALAPPDATA 'MoleHeroRuffle/Desktop/cache/log/ruffle.log'),
            (Join-Path $env:LOCALAPPDATA 'MoleHeroRuffle/cache/log/ruffle.log'))) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    throw 'ruffle.log not found.'
}

function ConvertTo-MhUtcKey([string]$Timestamp) {
    return ([DateTimeOffset]::Parse($Timestamp, [Globalization.CultureInfo]::InvariantCulture)).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ss')
}

function Get-MhLogWindow([string]$LogPath, [string]$Start, [string]$End) {
    $lo = ConvertTo-MhUtcKey $Start
    $hi = ConvertTo-MhUtcKey $End
    $lines = [Collections.Generic.List[string]]::new()
    $reader = [IO.StreamReader]::new($LogPath, [Text.Encoding]::UTF8, $true)
    try {
        $inWindow = $false
        while ($null -ne ($line = $reader.ReadLine())) {
            if ($line.Length -ge 19 -and $line.Substring(0, 4) -eq '2026') {
                $inWindow = ($line.Substring(0, 19) -ge $lo -and $line.Substring(0, 19) -le $hi)
            }
            # Continuation rows (hotspot entries) belong to the block of the
            # timestamped line above them, so they inherit that window state.
            if ($inWindow) { $lines.Add($line) }
        }
    } finally { $reader.Dispose() }
    return $lines
}

function Get-MhFieldValue([string]$Line, [string]$Name) {
    $m = [regex]::Match($Line, '(?:^|\s)' + [regex]::Escape($Name) + '=([0-9]+(?:\.[0-9]+)?)')
    if ($m.Success) { return [double]$m.Groups[1].Value }
    return $null
}

function Get-MhStageTable([object[]]$Stages) {
    $table = [ordered]@{}
    foreach ($stage in $Stages) {
        $table[$stage.stage] = [pscustomobject]@{
            windows = [int]$stage.windows
            samples = [int]$stage.samples
            mean_ms = [math]::Round([double]$stage.mean_ms, 3)
            p95_ms = [math]::Round([double]$stage.median_window_p95_ms, 3)
            p99_ms = if ($null -ne $stage.median_window_p99_ms) { [math]::Round([double]$stage.median_window_p99_ms, 3) } else { $null }
            max_ms = [math]::Round([double]$stage.max_ms, 3)
        }
    }
    return $table
}

function Invoke-MhReport {
    [CmdletBinding()]
    param(
        [ValidateRange(1, 2147483647)][int]$Session = 1,
        [ValidateRange(5, 3600)][int]$AlignSeconds = 71,
        [string]$SaveBaseline,
        [string]$CompareBaseline,
        [switch]$AsJson
    )
    $logPath = Get-MhRuffleLogPath
    $sessions = @(Get-MhLogs -Json -Session $Session | ConvertFrom-Json)
    if (!$sessions.Count) { throw 'No session found.' }
    $s = $sessions[$sessions.Count - 1]
    $start = ([DateTimeOffset]$s.start).ToString('o')
    $end = ([DateTimeOffset]$s.end).ToString('o')
    $duration = ([DateTimeOffset]$end - [DateTimeOffset]$start).TotalSeconds
    $alignEnd = ([DateTimeOffset]$start).AddSeconds($AlignSeconds).ToString('o')

    $summarize = Get-MhPerfScript 'summarize-frame-diagnostics.ps1'
    $full = & $summarize -LogPath $logPath -Start $start -End $end -AsJson | ConvertFrom-Json
    $align = $null
    if ($duration -gt $AlignSeconds) {
        $align = & $summarize -LogPath $logPath -Start $start -End $alignEnd -AsJson | ConvertFrom-Json
    }

    $lines = Get-MhLogWindow $logPath $start $end

    # Memory: first/last Memory stats inside the session window.
    $memory = @()
    $vm = $null
    foreach ($line in $lines) {
        if ($line -match 'Memory stats:') {
            $memory += [pscustomobject]@{
                time = $line.Substring(0, 19)
                proc_private_mib = Get-MhFieldValue $line 'proc_private_mib'
                proc_ws_mib = Get-MhFieldValue $line 'proc_ws_mib'
                shape_cpu_bytes = Get-MhFieldValue $line 'shape_cpu_bytes'
                bitmap_cpu_bytes = Get-MhFieldValue $line 'bitmap_cpu_bytes'
                active_shape_bytes = Get-MhFieldValue $line 'active_shape_bytes'
                gc_objects = Get-MhFieldValue $line 'gc_objects'
            }
        } elseif ($line -match 'Private VM breakdown:') {
            $vm = $line.Substring($line.IndexOf('Private VM breakdown:') + 22).Trim()
        }
    }
    $memorySummary = $null
    if ($memory.Count -ge 2) {
        $first = $memory[0]; $last = $memory[$memory.Count - 1]
        $span = ([DateTimeOffset]::Parse($last.time + 'Z') - [DateTimeOffset]::Parse($first.time + 'Z')).TotalSeconds
        if ($span -le 0) { $span = 1 }
        $memorySummary = [pscustomobject]@{
            samples = $memory.Count
            start_private_mib = $first.proc_private_mib
            end_private_mib = $last.proc_private_mib
            delta_private_mib = [math]::Round($last.proc_private_mib - $first.proc_private_mib, 1)
            slope_mib_per_s = [math]::Round(($last.proc_private_mib - $first.proc_private_mib) / $span, 4)
            start_ws_mib = $first.proc_ws_mib
            end_ws_mib = $last.proc_ws_mib
            last_shape_cpu_bytes = $last.shape_cpu_bytes
            last_active_shape_bytes = $last.active_shape_bytes
        }
    }

    # Slow frames: per-field totals.
    $slowFields = @('total', 'update', 'render', 'sock', 'avm2', 'pick', 'rec', 'draw', 'sub', 'pool', 'poll', 'tex', 'up_kib', 'tb', 'te', 'eh', 'tp', 'eo', 'ub', 'uu', 'ug')
    $slow = @($lines | Where-Object { $_ -match 'Slow frame:' })
    $slowTotals = [ordered]@{}
    foreach ($name in $slowFields) {
        $sum = 0.0; $max = 0.0; $nonzero = 0
        foreach ($line in $slow) {
            $value = Get-MhFieldValue $line $name
            if ($null -eq $value) { continue }
            $sum += $value
            if ($value -gt $max) { $max = $value }
            if ($value -gt 0) { $nonzero++ }
        }
        $slowTotals[$name] = [pscustomobject]@{ sum = [math]::Round($sum, 1); max = $max; nonzero = $nonzero }
    }

    # AVM2 hotspots: continuation rows after each header.
    $hot = @{}
    $inBlock = $false
    foreach ($line in $lines) {
        if ($line -match 'AVM2 hotspots') { $inBlock = $true; continue }
        if ($line.Length -ge 19 -and $line.Substring(0, 4) -eq '2026') { $inBlock = $false; continue }
        if (!$inBlock) { continue }
        $m = [regex]::Match($line, '^[0-9]+\s+(\S+)\s+calls=([0-9]+)\s+inclusive_us=([0-9]+)\s+self_us=([0-9]+)$')
        if (!$m.Success) { continue }
        $name = $m.Groups[1].Value
        if (!$hot.ContainsKey($name)) { $hot[$name] = @{ self_us = [int64]0; calls = [int64]0; windows = 0; max_self_us = [int64]0 } }
        $entry = $hot[$name]
        $entry.self_us += [int64]$m.Groups[4].Value
        $entry.calls += [int64]$m.Groups[2].Value
        $entry.windows++
        if ([int64]$m.Groups[4].Value -gt $entry.max_self_us) { $entry.max_self_us = [int64]$m.Groups[4].Value }
    }
    $hotTop = @($hot.GetEnumerator() | Sort-Object { $_.Value.self_us } -Descending | Select-Object -First 10 | ForEach-Object {
            [pscustomobject]@{
                name = $_.Key
                self_ms = [math]::Round($_.Value.self_us / 1000.0, 1)
                calls = $_.Value.calls
                windows = $_.Value.windows
                max_self_ms = [math]::Round($_.Value.max_self_us / 1000.0, 1)
            }
        })

    $result = [pscustomobject]@{
        version = 1
        commit = [string]$s.runtime_sha256
        start = $start
        end = $end
        duration_seconds = [math]::Round($duration, 1)
        exit_code = $s.exit_code
        panic_count = $s.panic_count
        slow_count = [int]$s.slow_count
        align_seconds = $AlignSeconds
        stages_full = Get-MhStageTable $full.stages
        stages_align = if ($align) { Get-MhStageTable $align.stages } else { $null }
        memory = $memorySummary
        private_vm = $vm
        slow_totals = $slowTotals
        slow_frame_per_second = if ($duration -gt 0) { [math]::Round($slow.Count / $duration, 4) } else { 0 }
        slow_ms_per_second = if ($duration -gt 0 -and $slowTotals['total']) { [math]::Round($slowTotals['total'].sum / $duration, 2) } else { 0 }
        hotspots = $hotTop
    }

    if ($SaveBaseline) {
        $dir = Split-Path -Parent $SaveBaseline
        if ($dir -and !(Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
        [IO.File]::WriteAllText((Resolve-Path -LiteralPath (Split-Path -Parent $SaveBaseline)).Path + '/' + (Split-Path -Leaf $SaveBaseline), ($result | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))
        Write-Output ("Baseline written: " + $SaveBaseline)
    }

    if ($CompareBaseline) {
        $base = Get-Content -LiteralPath $CompareBaseline -Raw | ConvertFrom-Json
        Write-Output ("# R6 report vs baseline (" + (Split-Path -Leaf $CompareBaseline) + ")")
        Write-Output ''
        Write-Output '| stage | baseline mean | current mean | delta | flag |'
        Write-Output '|---|---|---|---|---|'
        foreach ($stage in $result.stages_full.Keys) {
            $b = $base.stages_full.$stage
            $c = $result.stages_full[$stage]
            if ($null -eq $b -or $null -eq $c) { continue }
            $delta = ($c.mean_ms - $b.mean_ms) / [math]::Max(0.0001, $b.mean_ms) * 100
            $flag = if ($delta -gt 5) { 'REGRESSION' } elseif ($delta -lt -5) { 'improved' } else { 'flat' }
            Write-Output ("| {0} | {1} | {2} | {3:N1}% | {4} |" -f $stage, $b.mean_ms, $c.mean_ms, $delta, $flag)
        }
        Write-Output ''
        Write-Output ("slow frames: base={0} now={1}; slow ms/s: base={2} now={3}" -f $base.slow_count, $result.slow_count, $base.slow_ms_per_second, $result.slow_ms_per_second)
        if ($base.memory -and $result.memory) {
            Write-Output ("private slope MiB/s: base={0} now={1}" -f $base.memory.slope_mib_per_s, $result.memory.slope_mib_per_s)
        }
    }

    if ($AsJson) { $result | ConvertTo-Json -Depth 8; return }
    Write-Output ("session {0} -> {1} ({2:N0}s) commit={3} slow={4} panic={5}" -f $result.start, $result.end, $result.duration_seconds, $result.commit.Substring(0, 8), $result.slow_count, $result.panic_count)
    Write-Output ''
    Write-Output 'stages (full):'
    foreach ($stage in $result.stages_full.Keys) {
        $v = $result.stages_full[$stage]
        Write-Output ("  {0,-16} mean={1,7} p95={2,7} p99={3,7} max={4,8}" -f $stage, $v.mean_ms, $v.p95_ms, $v.p99_ms, $v.max_ms)
    }
    if ($result.stages_align) {
        Write-Output ("stages (first " + $AlignSeconds + "s):")
        foreach ($stage in $result.stages_align.Keys) {
            $v = $result.stages_align[$stage]
            Write-Output ("  {0,-16} mean={1,7} p95={2,7} p99={3,7} max={4,8}" -f $stage, $v.mean_ms, $v.p95_ms, $v.p99_ms, $v.max_ms)
        }
    }
    if ($result.memory) {
        Write-Output ("memory: private {0} -> {1} MiB ({2}) slope {3} MiB/s; ws {4} -> {5}" -f $result.memory.start_private_mib, $result.memory.end_private_mib, $result.memory.delta_private_mib, $result.memory.slope_mib_per_s, $result.memory.start_ws_mib, $result.memory.end_ws_mib)
    }
    if ($result.private_vm) { Write-Output ("private vm: " + $result.private_vm) }
    Write-Output ("slow frames: {0} ({1}/s, {2} ms/s)" -f $result.slow_count, $result.slow_frame_per_second, $result.slow_ms_per_second)
    Write-Output 'top hotspots:'
    foreach ($h in $result.hotspots) { Write-Output ("  {0,-58} self={1,8}ms calls={2}" -f $h.name, $h.self_ms, $h.calls) }
}
