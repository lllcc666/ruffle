#Requires -Version 7.0
# MoleHero tooling: logs layer. Dot-sourced by tools/mh.psm1; do not import directly.

function Get-MhLogs {
[CmdletBinding()]
param([ValidateRange(1, 2147483647)][int]$Session = 1, [switch]$AllSessions, [switch]$Json)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Join-Path $env:LOCALAPPDATA 'MoleHeroRuffle/Desktop/cache/log'
$hostPath = Join-Path $root 'host.log'
$logPath = Join-Path $root 'ruffle.log'
$panicPath = Join-Path $root 'runtime-panic.log'
function Hide-Secrets([string]$s) {
    [regex]::Replace($s, '(?i)\b(mm\s*=\s*)[^&#\s"''<>]*', '$1[REDACTED]')
}
function Local-Time([string]$s) {
    $d = [DateTime]::ParseExact($s, 'yyyy-MM-dd HH:mm:ss', [Globalization.CultureInfo]::InvariantCulture)
    [DateTimeOffset]::new($d, [TimeSpan]::FromHours(8))
}
function Field-Double([string]$Text, [string]$Pattern) {
    $m = [regex]::Match($Text, $Pattern)
    if (!$m.Success) { return $null }
    $d = 0.0
    if ([double]::TryParse($m.Groups[1].Value, [Globalization.NumberStyles]::AllowLeadingSign -bor [Globalization.NumberStyles]::AllowDecimalPoint, [Globalization.CultureInfo]::InvariantCulture, [ref]$d)) { return $d }
    return $null
}
function Field-Long([string]$Text, [string]$Pattern) {
    $m = [regex]::Match($Text, $Pattern)
    if (!$m.Success) { return $null }
    $n = 0L
    if ([long]::TryParse($m.Groups[1].Value, [ref]$n)) { return $n }
    return $null
}
function New-Session($time, $hash, $hostName) {
    [pscustomobject]@{
        start=$time; end=$null; end_inferred=$false; runtime_sha256=$hash; host=$hostName
        exit_code=$null; memory=[Collections.Generic.List[object]]::new()
        slow=[Collections.Generic.List[object]]::new(); errors=@{}; panic_count=0; ambiguous_lines=0
        gpu_live=[Collections.Generic.List[object]]::new(); private_vm=[Collections.Generic.List[object]]::new()
        graphics_backend=@{ preferred=$null; fallback=$null; api=$null; surface_format=$null }
    }
}
if (!(Test-Path -LiteralPath $hostPath -PathType Leaf)) { throw 'host.log not found.' }
if (!(Test-Path -LiteralPath $logPath -PathType Leaf)) { throw 'ruffle.log not found.' }
$sessions = [Collections.Generic.List[object]]::new()
$reader = [IO.StreamReader]::new($hostPath, [Text.Encoding]::Unicode, $true)
try {
    while ($null -ne ($line = $reader.ReadLine())) {
        if ($line -notmatch '^\[(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)\] runtime-sha256=([0-9a-fA-F]{64}) host=(.*?)(?: exit-code-dec=(\d+) exit-code=(0x[0-9a-fA-F]+))?$') { continue }
        $time = Local-Time $Matches[1]; $hash = $Matches[2].ToLowerInvariant()
        $hostName = Hide-Secrets $Matches[3]
        $code = if ($Matches.ContainsKey(4)) { $Matches[4] } else { $null }
        if ($null -eq $code) {
            $sessions.Add((New-Session $time $hash $hostName))
        } else {
            for ($i = $sessions.Count - 1; $i -ge 0; $i--) {
                $candidate = $sessions[$i]
                if ($null -eq $candidate.end -and $candidate.runtime_sha256 -eq $hash -and $candidate.host -eq $hostName -and $candidate.start -le $time) {
                    $candidate.end = $time; $candidate.exit_code = [long]$code; break
                }
            }
        }
    }
} finally { $reader.Dispose() }
if ($sessions.Count -eq 0) { throw 'No session start records found in host.log.' }
for ($i = 0; $i -lt $sessions.Count - 1; $i++) {
    if ($null -eq $sessions[$i].end) {
        $sessions[$i].end = $sessions[$i + 1].start
        $sessions[$i].end_inferred = $true
    }
}
if (!$AllSessions -and $Session -gt $sessions.Count) { throw "Session exceeds available sessions: $($sessions.Count)." }
$selected = if ($AllSessions) { @($sessions) } else { @($sessions[$sessions.Count - $Session]) }
$reader = [IO.StreamReader]::new($logPath, [Text.Encoding]::UTF8, $true)
try {
    while ($null -ne ($line = $reader.ReadLine())) {
        $isMemory = $line.Contains('Memory stats:')
        $isSlow = $line.Contains('Slow frame:')
        $isError = $line.Contains(' ERROR ')
        $isGpu = $line.Contains('GPU live:')
        $isVm = $line.Contains('Private VM breakdown:')
        $isBackend = $line -match 'Using (preferred|fallback) backend|Using graphics API|Using surface format'
        if (!$isMemory -and !$isSlow -and !$isError -and !$isGpu -and !$isVm -and !$isBackend) { continue }
        if ($line -notmatch '^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))\s') { continue }
        $time = [DateTimeOffset]::Parse($Matches[1], [Globalization.CultureInfo]::InvariantCulture)
        $owners = [Collections.Generic.List[object]]::new()
        $overlap = 0
        foreach ($s in $sessions) {
            if ($time -ge $s.start -and ($null -eq $s.end -or $time -le $s.end)) {
                $overlap++
                if ($AllSessions -or [object]::ReferenceEquals($s, $selected[0])) { $owners.Add($s) }
            }
        }
        if (!$owners.Count) { continue }
        $safeLine = Hide-Secrets $line
        $timeText = $time.ToOffset([TimeSpan]::FromHours(8)).ToString('o')
        foreach ($s in $owners) {
            if ($overlap -gt 1) { $s.ambiguous_lines++ }
            if ($isMemory) {
                $fields = @{}
                foreach ($m in [regex]::Matches($safeLine, '\b([a-z_]+)=([^\s]+)')) { $fields[$m.Groups[1].Value] = $m.Groups[2].Value }
                $s.memory.Add([pscustomobject]@{ time=$timeText; fields=$fields; line=$safeLine })
            }
            if ($isBackend) {
                $backendPatterns = @{
                    preferred = 'Using preferred backend:?\s*(?<v>\S.*?)\s*$'
                    fallback  = 'Using fallback backend:?\s*(?<v>\S.*?)\s*$'
                    api       = 'Using graphics API:?\s*(?<v>\S.*?)\s*$'
                    surface_format = 'Using surface format:?\s*(?<v>\S.*?)\s*$'
                }
                foreach ($key in $backendPatterns.Keys) {
                    if ($null -ne $s.graphics_backend[$key]) { continue }
                    $bm = [regex]::Match($safeLine, $backendPatterns[$key])
                    if ($bm.Success) { $s.graphics_backend[$key] = $bm.Groups['v'].Value.Trim() }
                }
            }
            if ($isGpu) {
                $s.gpu_live.Add([pscustomobject]@{
                    time=$timeText; line=$safeLine
                    bmp=Field-Long $safeLine 'bmp=(\d+)\(log='
                    bmp_log_mib=Field-Double $safeLine 'bmp=\d+\(log=([\d.]+)MiB'
                    bmp_al_mib=Field-Double $safeLine 'bmp=\d+\(log=[\d.]+MiB/64k=([\d.]+)MiB\)'
                    empty=Field-Long $safeLine 'empty=(\d+)\(log='
                    empty_log_mib=Field-Double $safeLine 'empty=\d+\(log=([\d.]+)MiB'
                    empty_al_mib=Field-Double $safeLine 'empty=\d+\(log=[\d.]+MiB/64k=([\d.]+)MiB\)'
                    empty_pool=Field-Long $safeLine 'empty_pool=(\d+)\('
                    empty_pool_mib=Field-Double $safeLine 'empty_pool=\d+\(([\d.]+)MiB\)'
                    pool=Field-Long $safeLine 'pool=(\d+)\(log='
                    pool_log_mib=Field-Double $safeLine 'pool=\d+\(log=([\d.]+)MiB'
                    pool_al_mib=Field-Double $safeLine 'pool=\d+\(log=[\d.]+MiB/al=([\d.]+)MiB\)'
                    pb_tex=Field-Long $safeLine 'pb_tex=(\d+)\('
                    pb_tex_mib=Field-Double $safeLine 'pb_tex=\d+\(([\d.]+)MiB\)'
                    mesh_buf=Field-Long $safeLine 'mesh_buf=(\d+)\('
                    mesh_buf_mib=Field-Double $safeLine 'mesh_buf=\d+\(([\d.]+)MiB\)'
                    other_buf=Field-Long $safeLine 'other_buf=(\d+)\('
                    other_buf_mib=Field-Double $safeLine 'other_buf=\d+\(([\d.]+)MiB\)'
                    total_log=Field-Double $safeLine 'total_log=([\d.]+)MiB'
                    total_al=Field-Double $safeLine 'total_al=([\d.]+)MiB'
                    pool_idle=Field-Double $safeLine 'pool_idle_mib=([\d.]+)'
                    pool_active=Field-Double $safeLine 'pool_active_mib=([\d.]+)'
                    deferred_tex=Field-Long $safeLine 'deferred_tex_count=(\d+)'
                    deferred_tex_mib=Field-Double $safeLine 'deferred_tex_mib=([\d.]+)'
                    deferred_buf=Field-Long $safeLine 'deferred_buf_count=(\d+)'
                    deferred_buf_mib=Field-Double $safeLine 'deferred_buf_mib=([\d.]+)'
                })
            }
            if ($isVm) {
                $top8 = @()
                $top8Match = [regex]::Match($safeLine, 'top8=\[([^\]]*)\]')
                if ($top8Match.Success -and $top8Match.Groups[1].Value.Trim()) {
                    $top8 = @($top8Match.Groups[1].Value.Split(',') | ForEach-Object { Field-Double $_ '^([\d.]+)$' })
                }
                $s.private_vm.Add([pscustomobject]@{
                    time=$timeText; line=$safeLine
                    priv_mib=Field-Double $safeLine 'priv=([\d.]+)MiB'
                    regs=Field-Long $safeLine 'priv=[\d.]+MiB\(regs=(\d+)\)'
                    mapped_mib=Field-Double $safeLine 'mapped=([\d.]+)MiB'
                    img_mib=Field-Double $safeLine 'img=([\d.]+)MiB'
                    lt1m=Field-Double $safeLine '<1M=([\d.]+)'
                    b1_16m=Field-Double $safeLine '(?<![\d-])1-16M=([\d.]+)'
                    b16_64m=Field-Double $safeLine '16-64M=([\d.]+)'
                    ge64m=Field-Double $safeLine '>=64M=([\d.]+)'
                    top_mib=Field-Double $safeLine '\btop=([\d.]+)MiB\]'
                    large_regs=Field-Long $safeLine 'large_regs=(\d+)'
                    huge_regs=Field-Long $safeLine 'huge_regs=(\d+)'
                    top8=$top8
                })
            }
            if ($isSlow) {
                $slowMatch = [regex]::Match($safeLine, 'Slow frame:\s+total=(?<total>\d+(?:\.\d+)?)ms\s+update=(?<update>\d+(?:\.\d+)?)ms\s+render=(?<render>\d+(?:\.\d+)?)ms(?:\s+frames=(?<frames>\d+))?(?<breakdown>(?:\s+.*)?)$')
                if ($slowMatch.Success) {
                    $frames = if ($slowMatch.Groups['frames'].Success) { [long]$slowMatch.Groups['frames'].Value } else { $null }
                    $breakdown = $slowMatch.Groups['breakdown'].Value.Trim()
                    if (!$breakdown) { $breakdown = $null }
                    $s.slow.Add([pscustomobject]@{ time=$timeText; total=[double]::Parse($slowMatch.Groups['total'].Value, [Globalization.CultureInfo]::InvariantCulture); update=[double]::Parse($slowMatch.Groups['update'].Value, [Globalization.CultureInfo]::InvariantCulture); render=[double]::Parse($slowMatch.Groups['render'].Value, [Globalization.CultureInfo]::InvariantCulture); frames=$frames; breakdown=$breakdown; line=$safeLine })
                }
            }
            if ($isError) {
                $template = $safeLine -replace '^\S+\s+ERROR\s+', '' -replace '(?i)https?://[^\s"''<>]+', '[URL]' -replace '\b\d+\b', '#'
                if (!$s.errors.ContainsKey($template)) { $s.errors[$template] = 0 }
                $s.errors[$template]++
            }
        }
    }
} finally { $reader.Dispose() }
# Legacy records have no escaping or unambiguous delimiter. Refuse attribution
# when a nested header or multiple timestamps make a record ambiguous.
$panicSummary = [pscustomobject]@{ unknown=0 }
function Add-Panic([string]$epoch) {
    $seconds = 0L
    if (!$epoch -or ![long]::TryParse($epoch, [ref]$seconds)) { $panicSummary.unknown++; return }
    try { $time = [DateTimeOffset]::FromUnixTimeSeconds($seconds) }
    catch { $panicSummary.unknown++; return }
    foreach ($s in $selected) { if ($time -ge $s.start -and ($null -eq $s.end -or $time -le $s.end)) { $s.panic_count++ } }
}
function Finish-LegacyPanic($record) {
    if ($record.ambiguous -or $record.timestamps -ne 1) { Add-Panic $null }
    else { Add-Panic $record.epoch }
}
if (Test-Path -LiteralPath $panicPath -PathType Leaf) {
    $legacyHeader = '^Game process \d+ panicked at (?:None|Some\(Location \{ file: "(?:[^"\\]|\\.)*", line: \d+, column: \d+ \}\))$|^thread(?: ''[^''\r\n]*'')? panicked at .+$'
    $singleLine = '^\[(?:ruffle-host|molehero)-panic\]\s+pid=(?<pid>\d+) utc_epoch_seconds=(?<epoch>\d+) utc=(?<utc>\S+) local=(?<local>\S+) location=(?<location>.*?) message=(?<message>"(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*")$'
    $pending = $null
    foreach ($line in [IO.File]::ReadLines($panicPath)) {
        $single = [regex]::Match($line, $singleLine)
        $isLegacyHeader = [regex]::IsMatch($line, $legacyHeader)
        if ($single.Success -or $isLegacyHeader) {
            if ($null -ne $pending) {
                if ($pending.timestamps -gt 0 -or $pending.body -eq 0 -or $pending.lastBlank) {
                    Finish-LegacyPanic $pending
                    $pending = $null
                } else {
                    $pending.ambiguous = $true
                    $pending.body++
                    $pending.lastBlank = $false
                    continue
                }
            }
            if ($single.Success) {
                $seconds = 0L
                $utc = [DateTimeOffset]::MinValue; $local = [DateTimeOffset]::MinValue
                $utcText = $single.Groups['utc'].Value; $localText = $single.Groups['local'].Value
                $isoTime = '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$'
                $valid = [long]::TryParse($single.Groups['epoch'].Value, [ref]$seconds) -and
                    $utcText -cmatch $isoTime -and $localText -cmatch $isoTime -and
                    [DateTimeOffset]::TryParse($utcText, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$utc) -and
                    [DateTimeOffset]::TryParse($localText, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$local)
                if ($valid -and $utc.Offset -eq [TimeSpan]::Zero -and $utc.ToUnixTimeSeconds() -eq $seconds -and $utc -eq $local) { Add-Panic $single.Groups['epoch'].Value }
                else { Add-Panic $null }
            } else {
                $pending = @{ body=0; lastBlank=$false; timestamps=0; epoch=$null; ambiguous=$false }
            }
            continue
        }
        if ($null -eq $pending) { continue }
        $timestamp = [regex]::Match($line, '^utc_epoch_seconds:\s*(?<epoch>\d+|unavailable)\s*$')
        if ($timestamp.Success) {
            $pending.timestamps++
            $pending.epoch = $timestamp.Groups['epoch'].Value
            if ($pending.timestamps -gt 1) { $pending.ambiguous = $true }
            $pending.lastBlank = $false
        } elseif ($line.Trim().Length -eq 0) {
            $pending.lastBlank = $true
        } else {
            if ($pending.timestamps -gt 0) { $pending.ambiguous = $true }
            $pending.body++
            $pending.lastBlank = $false
        }
    }
    if ($null -ne $pending) { Finish-LegacyPanic $pending }
}
$unknownPanics = $panicSummary.unknown
function Number($v) {
    if ($null -eq $v) { return $null }
    $m = [regex]::Match([string]$v, '^(?:Some\((?<number>-?\d+(?:\.\d+)?)\)|(?<number>-?\d+(?:\.\d+)?))$')
    if ($m.Success) {
        $number = [decimal]0
        if ([decimal]::TryParse($m.Groups['number'].Value, [Globalization.NumberStyles]::AllowLeadingSign -bor [Globalization.NumberStyles]::AllowDecimalPoint, [Globalization.CultureInfo]::InvariantCulture, [ref]$number)) { return $number }
    }
    return $null
}
$multiLogPath = Join-Path $root 'multiclients.log'
$multiclientsSummary = $null
if (Test-Path -LiteralPath $multiLogPath -PathType Leaf) {
    $multiLines = @()
    try { $multiLines = @(Get-Content -LiteralPath $multiLogPath -Encoding UTF8 -ErrorAction Stop) } catch { $multiLines = @() }
    $countWhere = { param($needle) @($multiLines | Where-Object { $_.Contains($needle) }).Count }
    $multiclientsSummary = [pscustomobject]@{
        path=$multiLogPath; lines=$multiLines.Count
        crystal_forwarded=(& $countWhere 'event=sync124 allowed=1')
        crystal_blocked=(& $countWhere 'event=sync124 allowed=0')
        change_card_forwarded=(& $countWhere 'event=sync125 allowed=1')
        change_card_blocked=(& $countWhere 'event=sync125 allowed=0')
        last=@($multiLines | Select-Object -Last 5 | ForEach-Object { Hide-Secrets ([string]$_) })
    }
}
$results = foreach ($s in $selected) {
    $delta = @{}
    $memorySamples = @($s.memory | Sort-Object time)
    foreach ($name in 'proc_private_mib','proc_ws_mib','rust_heap_mib','rust_heap_peak_mib','movies','audio_sounds','gc_objects','gc_cycles','movies_swept','sounds_unloaded','swf_bytes','bitmap_cpu_bytes','active_bitmap_bytes','active_shape_bytes','audio_bytes','evicted_shapes','evicted_bitmaps','evicted_cpu_bitmaps','evicted_caches','gc_debt','evict_rej_cool','evict_rej_shape','evict_rej_shared','evict_rej_unloaded','evict_scans','pool_cached_mib','pool_reserved_mib','pool_active_mib','readback_cached_mib','readback_reserved_mib','readback_mib','gc_total_kib') {
        $delta[$name] = $null
        if ($memorySamples.Count -ge 2) {
            $a = Number $memorySamples[0].fields[$name]; $b = Number $memorySamples[$memorySamples.Count - 1].fields[$name]
            if ($null -ne $a -and $null -ne $b) { $delta[$name] = $b - $a }
        }
    }
    $errorRows = @($s.errors.GetEnumerator() | Sort-Object Value -Descending | ForEach-Object { [pscustomobject]@{ template=$_.Key; count=$_.Value } })
    $errorCount = 0; foreach ($row in $errorRows) { $errorCount += $row.count }
    $max = @{}
    foreach ($name in 'total','update','render') { $max[$name] = if ($s.slow.Count) { ($s.slow | Measure-Object -Property $name -Maximum).Maximum } else { $null } }
    $backendObj = $null
    if ($s.graphics_backend.preferred -or $s.graphics_backend.fallback -or $s.graphics_backend.api -or $s.graphics_backend.surface_format) {
        $backendObj = [pscustomobject]@{ preferred=$s.graphics_backend.preferred; fallback=$s.graphics_backend.fallback; api=$s.graphics_backend.api; surface_format=$s.graphics_backend.surface_format }
    }
    $resultRow = [pscustomobject]@{
        runtime_sha256=$s.runtime_sha256; host=$s.host; start=$s.start.ToString('o')
        end=if ($s.end) { $s.end.ToString('o') } else { $null }; end_inferred=$s.end_inferred; exit_code=$s.exit_code
        panic_count=$s.panic_count; panic_without_timestamp=$unknownPanics; ambiguous_lines=$s.ambiguous_lines
        memory=$memorySamples; memory_delta=$delta
        graphics_backend=$backendObj; gpu_live=@($s.gpu_live | Sort-Object time); private_vm=@($s.private_vm | Sort-Object time)
        slow_count=$s.slow.Count; slow_max_ms=$max; slow_top10=@($s.slow | Sort-Object total -Descending | Select-Object -First 10)
        error_count=$errorCount; error_templates=$errorRows
    }
    if ($null -ne $multiclientsSummary) { $resultRow | Add-Member -NotePropertyName multiclients -NotePropertyValue $multiclientsSummary }
    $resultRow
}
if ($Json) { ConvertTo-Json -InputObject @($results) -Depth 12 } else {
    foreach ($r in $results) {
        Write-Output ("runtime-sha256={0} start={1} end={2} inferred={3} exit={4}" -f $r.runtime_sha256,$r.start,$r.end,$r.end_inferred,$r.exit_code)
        Write-Output ("panic={0}, panic_without_timestamp={1}, ambiguous_lines={2}" -f $r.panic_count,$r.panic_without_timestamp,$r.ambiguous_lines)
        if ($r.graphics_backend) {
            $gb = $r.graphics_backend
            Write-Output ("graphics_backend: preferred={0} fallback={1} api={2} surface_format={3}" -f ($gb.preferred ?? '—'), ($gb.fallback ?? '—'), ($gb.api ?? '—'), ($gb.surface_format ?? '—'))
        }
        if ($r.gpu_live.Count) {
            $gf = $r.gpu_live[0]; $gl = $r.gpu_live[$r.gpu_live.Count - 1]
            Write-Output ("gpu_live: total_al={0}->{1}MiB empty={2}->{3} pool_idle={4}->{5} deferred_tex={6}->{7}" -f $gf.total_al,$gl.total_al,$gf.empty,$gl.empty,$gf.pool_idle,$gl.pool_idle,$gf.deferred_tex,$gl.deferred_tex)
        }
        if ($r.private_vm.Count) {
            $vf = $r.private_vm[0]; $vl = $r.private_vm[$r.private_vm.Count - 1]
            Write-Output ("private_vm: priv={0}->{1}MiB lt1m={2}->{3} 16-64M={4}->{5} large_regs={6}->{7}" -f $vf.priv_mib,$vl.priv_mib,$vf.lt1m,$vl.lt1m,$vf.b16_64m,$vl.b16_64m,$vf.large_regs,$vl.large_regs)
        }
        foreach ($row in $r.memory) { Write-Output $row.line }
        Write-Output ('memory_delta=' + (ConvertTo-Json -InputObject $r.memory_delta -Compress))
        Write-Output ("slow_count={0} max_ms={1}" -f $r.slow_count,(ConvertTo-Json -InputObject $r.slow_max_ms -Compress))
        foreach ($row in $r.slow_top10) { Write-Output $row.line }
        Write-Output ("error_count={0}" -f $r.error_count)
        foreach ($row in $r.error_templates) { Write-Output ("{0} x {1}" -f $row.count,$row.template) }
        if ($r.PSObject.Properties.Name -contains 'multiclients' -and $null -ne $r.multiclients) {
            $mc = $r.multiclients
            Write-Output ("multiclients: lines={0} crystal_forwarded={1} crystal_blocked={2} change_card_forwarded={3} change_card_blocked={4}" -f $mc.lines,$mc.crystal_forwarded,$mc.crystal_blocked,$mc.change_card_forwarded,$mc.change_card_blocked)
            foreach ($mcLine in $mc.last) { Write-Output ("multiclients: {0}" -f $mcLine) }
        }
    }
}
}
