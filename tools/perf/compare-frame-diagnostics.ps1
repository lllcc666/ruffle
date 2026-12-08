#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BeforeLog, [Parameter(Mandatory)][string]$BeforeStart, [Parameter(Mandatory)][string]$BeforeEnd, [Parameter(Mandatory)][int]$BeforePlayerId,
    [Parameter(Mandatory)][string]$AfterLog, [Parameter(Mandatory)][string]$AfterStart, [Parameter(Mandatory)][string]$AfterEnd, [Parameter(Mandatory)][int]$AfterPlayerId,
    [switch]$AsJson
)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
if ($BeforePlayerId -lt 1 -or $AfterPlayerId -lt 1) { throw 'player_id 必须为正整数。' }
$tool = Join-Path $PSScriptRoot 'summarize-frame-diagnostics.ps1'
$b = & $tool -LogPath $BeforeLog -Start $BeforeStart -End $BeforeEnd -AsJson | ConvertFrom-Json
$a = & $tool -LogPath $AfterLog -Start $AfterStart -End $AfterEnd -AsJson | ConvertFrom-Json
$left = @{}; $right = @{}; foreach ($row in $b.stages) { if ($row.player_id -eq $BeforePlayerId) { $left[$row.stage] = $row } }; foreach ($row in $a.stages) { if ($row.player_id -eq $AfterPlayerId) { $right[$row.stage] = $row } }
if ($left.Count -eq 0 -or $right.Count -eq 0) { throw '至少一侧没有可用的指定 player_id 窗口；检查时间、版本和 player_id，或延长场景。' }
$rows = @((@($left.Keys) + @($right.Keys) | Sort-Object -Unique) | ForEach-Object {
    $x = $left[$_]; $y = $right[$_]
    [pscustomobject]@{
        stage=$_; before_windows=${x}?.windows; after_windows=${y}?.windows; before_samples=${x}?.samples; after_samples=${y}?.samples
        before_mean_ms=${x}?.mean_ms; after_mean_ms=${y}?.mean_ms
        mean_change_percent=if ($null -ne $x -and $null -ne $y -and $x.mean_ms -gt 0) { 100 * ($y.mean_ms / $x.mean_ms - 1) } else { $null }
        before_median_window_p95_ms=${x}?.median_window_p95_ms; after_median_window_p95_ms=${y}?.median_window_p95_ms; before_max_ms=${x}?.max_ms; after_max_ms=${y}?.max_ms
        before_p99_windows=${x}?.p99_windows; after_p99_windows=${y}?.p99_windows
        before_median_window_p99_ms=${x}?.median_window_p99_ms; after_median_window_p99_ms=${y}?.median_window_p99_ms
        p99_change_ms=if ($null -ne $x -and $null -ne $y -and $null -ne $x.median_window_p99_ms -and $null -ne $y.median_window_p99_ms -and $x.median_window_p99_ms -ne 0) { $y.median_window_p99_ms - $x.median_window_p99_ms } else { $null }
        p99_change_percent=if ($null -ne $x -and $null -ne $y -and $null -ne $x.median_window_p99_ms -and $null -ne $y.median_window_p99_ms -and $x.median_window_p99_ms -ne 0) { 100 * ($y.median_window_p99_ms / $x.median_window_p99_ms - 1) } else { $null }
    }
})
$meta = { param($o,$s,$e) [pscustomobject]@{ start=$s; end=$e; skipped_first_windows=$o.skipped_first_windows; skipped_discarded_windows=$o.skipped_discarded_windows; discarded_samples=$o.discarded_samples; malformed_rows=$o.malformed_rows } }
$res = [pscustomobject]@{ before_player_id=$BeforePlayerId; after_player_id=$AfterPlayerId; before=(& $meta $b $BeforeStart $BeforeEnd); after=(& $meta $a $AfterStart $AfterEnd); stages=$rows }
if ($AsJson) { $res | ConvertTo-Json -Depth 6 } else {
    Write-Output "旧版 player=$BeforePlayerId [$BeforeStart, $BeforeEnd)；新版 player=$AfterPlayerId [$AfterStart, $AfterEnd)。请人工核对两个运行时 SHA。"
    Write-Output '窗口 p95、p99 中位数不是总体分位数。'
    $rows | Format-Table stage, before_windows, after_windows, before_mean_ms, after_mean_ms, mean_change_percent, before_median_window_p95_ms, after_median_window_p95_ms, before_p99_windows, after_p99_windows, before_median_window_p99_ms, after_median_window_p99_ms, p99_change_ms, p99_change_percent -AutoSize
}
