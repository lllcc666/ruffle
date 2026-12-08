#Requires -Version 7.0
[CmdletBinding()]
param([Parameter(Mandatory)][string]$LogPath, [Parameter(Mandatory)][string]$Start, [Parameter(Mandatory)][string]$End, [switch]$AsJson)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$ci = [Globalization.CultureInfo]::InvariantCulture
function Parse-Time([string]$v) { if ($v -cnotmatch '(Z|[+-]\d{2}:\d{2})$') { throw "时间必须带时区: $v" }; [DateTimeOffset]::Parse($v, $ci) }
$t0 = Parse-Time $Start; $t1 = Parse-Time $End; if ($t1 -le $t0) { throw 'End 必须晚于 Start。' }
function Get-Val([string]$l, [string]$k) { $m = [regex]::Match($l, '(?:^|\s)' + $k + '=(?:"([^"]*)"|(\S+))'); if (!$m.Success) { throw "missing $k" }; if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value } }
function Get-Num([string]$l, [string]$k) { $v = [double]::Parse((Get-Val $l $k), $ci); if (![double]::IsFinite($v) -or $v -lt 0) { throw "invalid $k" }; $v }

$groups = @{}; $seen = @{}; $skipFirst = 0; $skipDisc = 0; $discSamples = 0; $bad = 0
$rd = [IO.StreamReader]::new((Resolve-Path -LiteralPath $LogPath).Path, [Text.Encoding]::UTF8, $true)
try {
    while ($null -ne ($line = $rd.ReadLine())) {
        if (!$line.Contains('frame diagnostics:')) { continue }
        try {
            if ($line -notmatch '^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))\s') { throw 'ts' }
            $ts = Parse-Time $Matches[1]; if ($ts -lt $t0 -or $ts -ge $t1) { continue }
            $pl = [int](Get-Val $line 'player_id'); $st = Get-Val $line 'stage'
            if ($pl -lt 1 -or $st -cnotmatch '^[a-z0-9_]+$') { throw 'id' }
            $n = [int](Get-Val $line 'n'); $mean = Get-Num $line 'mean_ms'; $p95 = Get-Num $line 'p95_ms'; $max = Get-Num $line 'max_ms'; $disc = [long](Get-Val $line 'discarded')
            $p99 = $null
            if ($line -cmatch '(?:^|\s)p99_ms=') { $p99 = Get-Num $line 'p99_ms' }
            if ($n -le 0 -or $disc -lt 0 -or $p95 -gt $max -or $mean -gt $max -or ($null -ne $p99 -and ($p99 -lt $p95 -or $p99 -gt $max))) { throw 'bounds' }
        } catch { $bad++; continue }
        $k = "$pl/$st"
        if (!$seen.ContainsKey($k)) { $seen[$k] = $true; $skipFirst++; continue }
        if ($disc -gt 0) { $skipDisc++; $discSamples += $disc; continue }
        if (!$groups.ContainsKey($k)) { $groups[$k] = [pscustomobject]@{ player_id=$pl; stage=$st; windows=0; samples=0; wsum=0.0; p95s=[Collections.Generic.List[double]]::new(); p99s=[Collections.Generic.List[double]]::new(); max_ms=0.0 } }
        $g = $groups[$k]; $g.windows++; $g.samples += $n; $g.wsum += $mean * $n; $g.p95s.Add($p95); if ($null -ne $p99) { $g.p99s.Add($p99) }; $g.max_ms = [Math]::Max($g.max_ms, $max)
    }
} finally { $rd.Dispose() }

$rows = @($groups.Values | Sort-Object player_id, stage | ForEach-Object {
    $s = @($_.p95s | Sort-Object); $m = [int][Math]::Floor($s.Count / 2)
    $med = if ($s.Count % 2) { $s[$m] } else { ($s[$m - 1] + $s[$m]) / 2 }
    $p99med = $null
    if ($_.p99s.Count) {
        $p99sorted = @($_.p99s | Sort-Object); $p99mid = [int][Math]::Floor($p99sorted.Count / 2)
        $p99med = if ($p99sorted.Count % 2) { $p99sorted[$p99mid] } else { ($p99sorted[$p99mid - 1] + $p99sorted[$p99mid]) / 2 }
    }
    [pscustomobject]@{ player_id=$_.player_id; stage=$_.stage; windows=$_.windows; samples=$_.samples; mean_ms=$_.wsum / $_.samples; median_window_p95_ms=$med; p99_windows=$_.p99s.Count; median_window_p99_ms=$p99med; max_ms=$_.max_ms }
})
$res = [pscustomobject]@{ start=$Start; end=$End; skipped_first_windows=$skipFirst; skipped_discarded_windows=$skipDisc; discarded_samples=$discSamples; malformed_rows=$bad; stages=$rows }
if ($AsJson) { $res | ConvertTo-Json -Depth 5 } else {
    Write-Output "区间 [$Start, $End)：跳过首窗口=$skipFirst，含丢弃窗口=$skipDisc（样本=$discSamples），无法解析=$bad。"
    Write-Output 'CPU 墙钟：阶段可重叠；窗口 p95、p99 中位数均非总体分位数，非游戏帧率或 GPU 时间。'
    if ($rows.Count -eq 0) { Write-Output '没有可用窗口；请延长稳定场景或检查时间和版本。' } else { $rows | Format-Table player_id, stage, windows, samples, mean_ms, median_window_p95_ms, p99_windows, median_window_p99_ms, max_ms -AutoSize }
}
