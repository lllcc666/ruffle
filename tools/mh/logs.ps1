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
function New-Session($time, $hash, $hostName) {
    [pscustomobject]@{
        start=$time; end=$null; end_inferred=$false; runtime_sha256=$hash; host=$hostName
        exit_code=$null; memory=[Collections.Generic.List[object]]::new()
        slow=[Collections.Generic.List[object]]::new(); errors=@{}; panic_count=0; ambiguous_lines=0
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
        if (!$isMemory -and !$isSlow -and !$isError) { continue }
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
    $singleLine = '^\[molehero-panic\] pid=(?<pid>\d+) utc_epoch_seconds=(?<epoch>\d+) utc=(?<utc>\S+) local=(?<local>\S+) location=(?<location>.*?) message=(?<message>"(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*")$'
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
$results = foreach ($s in $selected) {
    $delta = @{}
    $memorySamples = @($s.memory | Sort-Object time)
    foreach ($name in 'proc_private_mib','proc_ws_mib','rust_heap_mib','rust_heap_peak_mib','movies','audio_sounds','gc_objects','gc_cycles','movies_swept','sounds_unloaded','swf_bytes','bitmap_cpu_bytes','active_bitmap_bytes','active_shape_bytes','audio_bytes','evicted_shapes','evicted_bitmaps','evict_rej_cool','evict_rej_shape','evict_rej_shared','pool_cached_mib','pool_reserved_mib','pool_active_mib','readback_cached_mib','readback_reserved_mib','readback_mib','gc_total_kib') {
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
    [pscustomobject]@{
        runtime_sha256=$s.runtime_sha256; host=$s.host; start=$s.start.ToString('o')
        end=if ($s.end) { $s.end.ToString('o') } else { $null }; end_inferred=$s.end_inferred; exit_code=$s.exit_code
        panic_count=$s.panic_count; panic_without_timestamp=$unknownPanics; ambiguous_lines=$s.ambiguous_lines
        memory=$memorySamples; memory_delta=$delta
        slow_count=$s.slow.Count; slow_max_ms=$max; slow_top10=@($s.slow | Sort-Object total -Descending | Select-Object -First 10)
        error_count=$errorCount; error_templates=$errorRows
    }
}
if ($Json) { ConvertTo-Json -InputObject @($results) -Depth 12 } else {
    foreach ($r in $results) {
        Write-Output ("runtime-sha256={0} start={1} end={2} inferred={3} exit={4}" -f $r.runtime_sha256,$r.start,$r.end,$r.end_inferred,$r.exit_code)
        Write-Output ("panic={0}, panic_without_timestamp={1}, ambiguous_lines={2}" -f $r.panic_count,$r.panic_without_timestamp,$r.ambiguous_lines)
        foreach ($row in $r.memory) { Write-Output $row.line }
        Write-Output ('memory_delta=' + (ConvertTo-Json -InputObject $r.memory_delta -Compress))
        Write-Output ("slow_count={0} max_ms={1}" -f $r.slow_count,(ConvertTo-Json -InputObject $r.slow_max_ms -Compress))
        foreach ($row in $r.slow_top10) { Write-Output $row.line }
        Write-Output ("error_count={0}" -f $r.error_count)
        foreach ($row in $r.error_templates) { Write-Output ("{0} x {1}" -f $row.count,$row.template) }
    }
}
}
