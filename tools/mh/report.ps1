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

function Get-MhProp($Obj, [string]$Name) {
    if ($null -eq $Obj) { return $null }
    $prop = $Obj.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

function ConvertTo-MhDouble($Value) {
    if ($null -eq $Value) { return $null }
    if ($Value -is [double] -or $Value -is [decimal] -or $Value -is [long] -or $Value -is [int]) { return [double]$Value }
    $d = 0.0
    if ([double]::TryParse([string]$Value, [Globalization.NumberStyles]::AllowLeadingSign -bor [Globalization.NumberStyles]::AllowDecimalPoint, [Globalization.CultureInfo]::InvariantCulture, [ref]$d)) { return $d }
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
        [ValidateRange(0, 2147483647)][int]$Last = 0,
        [switch]$Timeline,
        [switch]$AsJson
    )
    $logPath = Get-MhRuffleLogPath
    if ($Last -gt 0) {
        $allSessions = @(Get-MhLogs -Json -AllSessions | ConvertFrom-Json)
        if (!$allSessions.Count) { throw 'No session found.' }
        $summarizeLast = Get-MhPerfScript 'summarize-frame-diagnostics.ps1'
        $rows = @()
        foreach ($sess in @($allSessions | Select-Object -Last $Last)) {
            $stageTable = [ordered]@{}
            $sessDuration = $null
            $sessStart = Get-MhProp $sess 'start'
            $sessEnd = Get-MhProp $sess 'end'
            if ($sessStart -and $sessEnd) {
                try {
                    $sessDuration = [math]::Round(([DateTimeOffset]$sessEnd - [DateTimeOffset]$sessStart).TotalSeconds, 1)
                    $fullSess = & $summarizeLast -LogPath $logPath -Start ([DateTimeOffset]$sessStart).ToString('o') -End ([DateTimeOffset]$sessEnd).ToString('o') -AsJson | ConvertFrom-Json
                    $stageTable = Get-MhStageTable $fullSess.stages
                } catch { $stageTable = [ordered]@{} }
            }
            $memRaw = Get-MhProp $sess 'memory'
            $mem = if ($null -eq $memRaw) { @() } else { @($memRaw) }
            $memDelta = Get-MhProp $sess 'memory_delta'
            $firstFields = if ($mem.Count) { Get-MhProp $mem[0] 'fields' } else { $null }
            $lastFields = if ($mem.Count) { Get-MhProp $mem[$mem.Count - 1] 'fields' } else { $null }
            $gpuRaw = Get-MhProp $sess 'gpu_live'
            $gpuArr = if ($null -eq $gpuRaw) { @() } else { @($gpuRaw) }
            $vmRaw = Get-MhProp $sess 'private_vm'
            $vmArr = if ($null -eq $vmRaw) { @() } else { @($vmRaw) }
            $gpuLastS = if ($gpuArr.Count) { $gpuArr[$gpuArr.Count - 1] } else { $null }
            $vmLastS = if ($vmArr.Count) { $vmArr[$vmArr.Count - 1] } else { $null }
            $gbObj = Get-MhProp $sess 'graphics_backend'
            $gbText = $null
            if ($gbObj) { $gbText = (Get-MhProp $gbObj 'api') ?? (Get-MhProp $gbObj 'preferred') ?? (Get-MhProp $gbObj 'fallback') ?? (Get-MhProp $gbObj 'surface_format') }
            $slowProp = Get-MhProp $sess 'slow_count'
            $slowCountS = if ($null -eq $slowProp) { 0 } else { [int]$slowProp }
            $shaFullS = [string](Get-MhProp $sess 'runtime_sha256')
            $rtSt = if ($stageTable.Contains('render_total')) { $stageTable['render_total'] } else { $null }
            $avSt = if ($stageTable.Contains('avm2_frame')) { $stageTable['avm2_frame'] } else { $null }
            $gcSt = if ($stageTable.Contains('gc_step')) { $stageTable['gc_step'] } else { $null }
            $rows += [pscustomobject]@{
                session_start = $sessStart
                runtime_sha256 = $shaFullS
                runtime_sha256_short = if ($shaFullS.Length -gt 8) { $shaFullS.Substring(0, 8) } else { $shaFullS }
                duration_seconds = $sessDuration
                graphics_backend = $gbText
                private_first_mib = ConvertTo-MhDouble (Get-MhProp $firstFields 'proc_private_mib')
                private_last_mib = ConvertTo-MhDouble (Get-MhProp $lastFields 'proc_private_mib')
                ws_first_mib = ConvertTo-MhDouble (Get-MhProp $firstFields 'proc_ws_mib')
                ws_last_mib = ConvertTo-MhDouble (Get-MhProp $lastFields 'proc_ws_mib')
                lt1m_mib = ConvertTo-MhDouble (Get-MhProp $vmLastS 'lt1m')
                b16_64m_mib = ConvertTo-MhDouble (Get-MhProp $vmLastS 'b16_64m')
                gpu_total_al_mib = ConvertTo-MhDouble (Get-MhProp $gpuLastS 'total_al')
                gpu_empty = ConvertTo-MhDouble (Get-MhProp $gpuLastS 'empty')
                shape_cpu_bytes = ConvertTo-MhDouble (Get-MhProp $lastFields 'shape_cpu_bytes')
                evict_scans = ConvertTo-MhDouble (Get-MhProp $lastFields 'evict_scans')
                evict_rej_shared = ConvertTo-MhDouble (Get-MhProp $lastFields 'evict_rej_shared')
                evicted_shapes = ConvertTo-MhDouble (Get-MhProp $lastFields 'evicted_shapes')
                evicted_bitmaps = ConvertTo-MhDouble (Get-MhProp $lastFields 'evicted_bitmaps')
                evicted_caches = ConvertTo-MhDouble (Get-MhProp $lastFields 'evicted_caches')
                render_total_mean_ms = if ($rtSt) { $rtSt.mean_ms } else { $null }
                render_total_p95_ms = if ($rtSt) { $rtSt.p95_ms } else { $null }
                render_total_p99_ms = if ($rtSt) { $rtSt.p99_ms } else { $null }
                render_total_max_ms = if ($rtSt) { $rtSt.max_ms } else { $null }
                avm2_frame_mean_ms = if ($avSt) { $avSt.mean_ms } else { $null }
                avm2_frame_p95_ms = if ($avSt) { $avSt.p95_ms } else { $null }
                gc_step_mean_ms = if ($gcSt) { $gcSt.mean_ms } else { $null }
                gc_step_p95_ms = if ($gcSt) { $gcSt.p95_ms } else { $null }
                slow_count = $slowCountS
                slow_per_second = if ($sessDuration) { [math]::Round($slowCountS / [double]$sessDuration, 4) } else { $null }
            }
        }
        if ($AsJson) { $rows | ConvertTo-Json -Depth 8; return }
        $fmtN = { param($v, $dec) if ($null -eq $v) { '—' } else { (('{0:N' + $dec + '}') -f [double]$v) } }
        $fmtS = { param($v) if ($null -eq $v -or [string]$v -eq '') { '—' } else { [string]$v } }
        Write-Output ('report -Last ' + $Last + ': ' + $rows.Count + ' session(s)')
        Write-Output 'sha8 dur_s backend private(first->last) ws(first->last) <1M 16-64M gpu_total_al gpu_empty shape_cpu evict_scans evict_rej_shared evicted(s/b/c) render_total(mean/p95/p99/max) avm2(mean/p95) gc_step(mean/p95) slow(/s)'
        foreach ($rrow in $rows) {
            Write-Output ('{0} dur={1} backend={2} priv={3}->{4} ws={5}->{6} <1M={7} 16-64M={8} total_al={9} empty={10} shape_cpu={11} evict={12}/{13} evicted={14}/{15}/{16} render_total={17}/{18}/{19}/{20} avm2={21}/{22} gc={23}/{24} slow={25}({26}/s)' -f $rrow.runtime_sha256_short, (& $fmtN $rrow.duration_seconds 1), (& $fmtS $rrow.graphics_backend), (& $fmtN $rrow.private_first_mib 1), (& $fmtN $rrow.private_last_mib 1), (& $fmtN $rrow.ws_first_mib 1), (& $fmtN $rrow.ws_last_mib 1), (& $fmtN $rrow.lt1m_mib 1), (& $fmtN $rrow.b16_64m_mib 1), (& $fmtN $rrow.gpu_total_al_mib 1), (& $fmtN $rrow.gpu_empty 0), (& $fmtN $rrow.shape_cpu_bytes 0), (& $fmtN $rrow.evict_scans 0), (& $fmtN $rrow.evict_rej_shared 0), (& $fmtN $rrow.evicted_shapes 0), (& $fmtN $rrow.evicted_bitmaps 0), (& $fmtN $rrow.evicted_caches 0), (& $fmtN $rrow.render_total_mean_ms 3), (& $fmtN $rrow.render_total_p95_ms 3), (& $fmtN $rrow.render_total_p99_ms 3), (& $fmtN $rrow.render_total_max_ms 3), (& $fmtN $rrow.avm2_frame_mean_ms 3), (& $fmtN $rrow.avm2_frame_p95_ms 3), (& $fmtN $rrow.gc_step_mean_ms 3), (& $fmtN $rrow.gc_step_p95_ms 3), $rrow.slow_count, (& $fmtN $rrow.slow_per_second 4))
        }
        return
    }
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
    $timelineRows = @()
    if ($Timeline) {
        $byTime = [ordered]@{}
        foreach ($line in $lines) {
            if ($line -notmatch 'frame diagnostics:') { continue }
            # Merge stages emitted milliseconds apart into one window row by truncating to seconds.
            $timeMatch = [regex]::Match($line, '^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.\d+)?(?:Z|[+-]\d\d:\d\d)?\s')
            if (!$timeMatch.Success) { continue }
            $stageM = [regex]::Match($line, 'stage="(?<s>[^"]+)"')
            if (!$stageM.Success) { continue }
            $stageName = $stageM.Groups['s'].Value
            if ($stageName -notin @('render_total', 'render_record', 'wgpu_submit', 'avm2_frame', 'gc_step')) { continue }
            $meanM = [regex]::Match($line, '(?:^|\s)mean_ms=([0-9]+(?:\.[0-9]+)?)')
            if (!$meanM.Success) { continue }
            $timeKey = $timeMatch.Groups[1].Value
            if (!$byTime.Contains($timeKey)) { $byTime[$timeKey] = @{} }
            $byTime[$timeKey][$stageName] = [double]::Parse($meanM.Groups[1].Value, [Globalization.CultureInfo]::InvariantCulture)
        }
        $timelineRows = @($byTime.GetEnumerator() | Sort-Object Key | ForEach-Object {
            $h = $_.Value
            $rt = if ($h.ContainsKey('render_total')) { $h['render_total'] } else { $null }
            $rr = if ($h.ContainsKey('render_record')) { $h['render_record'] } else { $null }
            $wsb = if ($h.ContainsKey('wgpu_submit')) { $h['wgpu_submit'] } else { $null }
            [pscustomobject]@{
                time = $_.Key
                render_total = $rt
                render_record = $rr
                wgpu_submit = $wsb
                avm2_frame = if ($h.ContainsKey('avm2_frame')) { $h['avm2_frame'] } else { $null }
                gc_step = if ($h.ContainsKey('gc_step')) { $h['gc_step'] } else { $null }
                residual = if ($null -ne $rt -and $null -ne $rr -and $null -ne $wsb) { [math]::Round($rt - $rr - $wsb, 3) } else { $null }
            }
        })
    }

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
                gc_debt = Get-MhFieldValue $line 'gc_debt'
                evicted_shapes = Get-MhFieldValue $line 'evicted_shapes'
                evicted_bitmaps = Get-MhFieldValue $line 'evicted_bitmaps'
                evicted_cpu_bitmaps = Get-MhFieldValue $line 'evicted_cpu_bitmaps'
                evicted_caches = Get-MhFieldValue $line 'evicted_caches'
                evict_scans = Get-MhFieldValue $line 'evict_scans'
                evict_rej_shared = Get-MhFieldValue $line 'evict_rej_shared'
            }
        } elseif ($line -match 'Private VM breakdown:') {
            $vm = $line.Substring($line.IndexOf('Private VM breakdown:') + 22).Trim()
        }
    }
    $memorySummary = $null
    if ($memory.Count -ge 2) {
        $memFirst = $memory[0]
        $memLast = $memory[$memory.Count - 1]
        $span = ([DateTimeOffset]::Parse($memLast.time + 'Z') - [DateTimeOffset]::Parse($memFirst.time + 'Z')).TotalSeconds
        if ($span -le 0) { $span = 1 }
        $memorySummary = [pscustomobject]@{
            samples = $memory.Count
            start_private_mib = $memFirst.proc_private_mib
            end_private_mib = $memLast.proc_private_mib
            delta_private_mib = [math]::Round($memLast.proc_private_mib - $memFirst.proc_private_mib, 1)
            slope_mib_per_s = [math]::Round(($memLast.proc_private_mib - $memFirst.proc_private_mib) / $span, 4)
            start_ws_mib = $memFirst.proc_ws_mib
            end_ws_mib = $memLast.proc_ws_mib
            last_shape_cpu_bytes = $memLast.shape_cpu_bytes
            last_active_shape_bytes = $memLast.active_shape_bytes
            gc_debt = $memLast.gc_debt
            evicted_shapes = $memLast.evicted_shapes
            evicted_bitmaps = $memLast.evicted_bitmaps
            evicted_cpu_bitmaps = $memLast.evicted_cpu_bitmaps
            evicted_caches = $memLast.evicted_caches
            evict_scans = $memLast.evict_scans
            evict_rej_shared = $memLast.evict_rej_shared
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

    $sessGpuRaw = Get-MhProp $s 'gpu_live'
    $sessVmRaw = Get-MhProp $s 'private_vm'
    $gpuFirst = if ($sessGpuRaw -and @($sessGpuRaw).Count) { @($sessGpuRaw)[0] } else { $null }
    $gpuLast = if ($sessGpuRaw -and @($sessGpuRaw).Count) { @($sessGpuRaw)[@($sessGpuRaw).Count - 1] } else { $null }
    $vmFirst = if ($sessVmRaw -and @($sessVmRaw).Count) { @($sessVmRaw)[0] } else { $null }
    $vmLast = if ($sessVmRaw -and @($sessVmRaw).Count) { @($sessVmRaw)[@($sessVmRaw).Count - 1] } else { $null }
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
        timeline = @($timelineRows)
        graphics_backend = Get-MhProp $s 'graphics_backend'
        gpu_live_first = $gpuFirst
        gpu_live_last = $gpuLast
        private_vm_first = $vmFirst
        private_vm_last = $vmLast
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

    $textDash = { param($v) if ($null -eq $v) { '—' } else { [string]$v } }
    $textNum = { param($v) if ($null -eq $v) { '—' } else { ('{0:N3}' -f [double]$v) } }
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
    if ($result.graphics_backend) {
        $gbT = $result.graphics_backend
        Write-Output ("graphics backend: preferred={0} fallback={1} api={2} surface_format={3}" -f (& $textDash (Get-MhProp $gbT 'preferred')), (& $textDash (Get-MhProp $gbT 'fallback')), (& $textDash (Get-MhProp $gbT 'api')), (& $textDash (Get-MhProp $gbT 'surface_format')))
    }
    if ($result.gpu_live_last) {
        Write-Output ("gpu live: total_al {0}->{1} MiB empty {2}->{3} pool_idle {4}->{5} deferred_tex {6}->{7}" -f (& $textDash $result.gpu_live_first.total_al), (& $textDash $result.gpu_live_last.total_al), (& $textDash $result.gpu_live_first.empty), (& $textDash $result.gpu_live_last.empty), (& $textDash $result.gpu_live_first.pool_idle), (& $textDash $result.gpu_live_last.pool_idle), (& $textDash $result.gpu_live_first.deferred_tex), (& $textDash $result.gpu_live_last.deferred_tex))
    }
    if ($result.private_vm_last) {
        $top8Raw = Get-MhProp $result.private_vm_last 'top8'
        $top8Text = if ($null -eq $top8Raw) { '' } else { (@($top8Raw) -join ',') }
        Write-Output ("private vm structured: priv {0}->{1} MiB lt1m={2} 16-64M={3} large_regs={4} top8=[{5}]" -f (& $textDash $result.private_vm_first.priv_mib), (& $textDash $result.private_vm_last.priv_mib), (& $textDash $result.private_vm_last.lt1m), (& $textDash $result.private_vm_last.b16_64m), (& $textDash $result.private_vm_last.large_regs), $top8Text)
    }
    if ($result.memory) {
        Write-Output ("gc/evict: gc_debt={0} evicted_shapes={1} evicted_bitmaps={2} evicted_caches={3} evict_scans={4} evict_rej_shared={5}" -f (& $textDash $result.memory.gc_debt), (& $textDash $result.memory.evicted_shapes), (& $textDash $result.memory.evicted_bitmaps), (& $textDash $result.memory.evicted_caches), (& $textDash $result.memory.evict_scans), (& $textDash $result.memory.evict_rej_shared))
    }
    Write-Output ("slow frames: {0} ({1}/s, {2} ms/s)" -f $result.slow_count, $result.slow_frame_per_second, $result.slow_ms_per_second)
    Write-Output 'top hotspots:'
    foreach ($h in $result.hotspots) { Write-Output ("  {0,-58} self={1,8}ms calls={2}" -f $h.name, $h.self_ms, $h.calls) }
    if ($Timeline) {
        Write-Output ''
        Write-Output 'timeline:'
        Write-Output 'time render_total render_record wgpu_submit avm2_frame gc_step residual'
        foreach ($trow in $result.timeline) {
            Write-Output ('{0} {1} {2} {3} {4} {5} {6}' -f $trow.time, (& $textNum $trow.render_total), (& $textNum $trow.render_record), (& $textNum $trow.wgpu_submit), (& $textNum $trow.avm2_frame), (& $textNum $trow.gc_step), (& $textNum $trow.residual))
        }
    }
}
