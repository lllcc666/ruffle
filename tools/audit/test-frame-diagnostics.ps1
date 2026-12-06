#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$fixture = Join-Path $repo 'build/fixture-frame-diagnostics'
if (Test-Path -LiteralPath $fixture) { throw "Test directory already exists: $fixture" }
New-Item -ItemType Directory -Path $fixture | Out-Null
try {
    $log = Join-Path $fixture 'ruffle.log'
    $lines = @(
        '2026-12-06T10:00:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="render_total" n=300 mean_ms=100 p95_ms=100 max_ms=100 discarded=0',
        '2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="render_total" n=300 mean_ms=2 p95_ms=7 max_ms=10 discarded=0',
        '2026-12-06T10:02:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="render_total" n=300 mean_ms=4 p95_ms=9 max_ms=20 discarded=0',
        '2026-12-06T10:03:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="render_total" n=300 mean_ms=5 p95_ms=9 max_ms=20 discarded=2',
        '2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="update_total" n=600 mean_ms=1 p95_ms=2 max_ms=3 discarded=0',
        '2026-12-06T10:02:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="update_total" n=600 mean_ms=3 p95_ms=4 max_ms=5 discarded=0',
        '2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=2 stage="render_total" n=300 mean_ms=1 p95_ms=2 max_ms=3 discarded=0',
        '2026-12-06T10:02:00Z INFO ruffle: frame diagnostics: CPU player_id=2 stage="render_total" n=300 mean_ms=8 p95_ms=9 max_ms=10 discarded=0',
        '2026-12-06T10:03:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="render_total" n=300 mean_ms=broken p95_ms=9 max_ms=20 discarded=0',
        '2026-12-06T10:04:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage="render_total" n=300 mean_ms=100 p95_ms=100 max_ms=100 discarded=0'
    )
    [IO.File]::WriteAllLines($log, $lines, [Text.UTF8Encoding]::new($false))
    $tool = Join-Path $PSScriptRoot 'summarize-frame-diagnostics.ps1'
    $result = & $tool -LogPath $log -Start '2026-12-06T18:00:00+08:00' -End '2026-12-06T18:04:00+08:00' -AsJson | ConvertFrom-Json
    if ($result.skipped_first_windows -ne 3 -or $result.skipped_discarded_windows -ne 1 -or $result.discarded_samples -ne 2 -or $result.malformed_rows -ne 1 -or @($result.stages).Count -ne 3) { throw 'Unexpected filtering counts.' }
    $render = @($result.stages | Where-Object { $_.player_id -eq 1 -and $_.stage -eq 'render_total' })
    if ($render.Count -ne 1 -or $render[0].windows -ne 2 -or $render[0].samples -ne 600 -or $render[0].mean_ms -ne 3 -or $render[0].median_window_p95_ms -ne 8 -or $render[0].max_ms -ne 20) { throw 'Unexpected render summary.' }
    $other = @($result.stages | Where-Object { $_.player_id -eq 2 -and $_.stage -eq 'render_total' })
    if ($other.Count -ne 1 -or $other[0].mean_ms -ne 8) { throw 'Player windows were mixed.' }
    $rejected = $false
    try { & $tool -LogPath $log -Start '2026-12-06T18:00:00' -End '2026-12-06T18:04:00+08:00' -AsJson | Out-Null } catch { $rejected = $true }
    if (!$rejected) { throw 'A time without a timezone was accepted.' }
    $compare = Join-Path $PSScriptRoot 'compare-frame-diagnostics.ps1'
    $comparison = & $compare -BeforeLog $log -BeforeStart '2026-12-06T18:00:00+08:00' -BeforeEnd '2026-12-06T18:04:00+08:00' -BeforePlayerId 1 -AfterLog $log -AfterStart '2026-12-06T18:00:00+08:00' -AfterEnd '2026-12-06T18:04:00+08:00' -AfterPlayerId 2 -AsJson | ConvertFrom-Json
    $compared = @($comparison.stages | Where-Object { $_.stage -eq 'render_total' })
    if ($compared.Count -ne 1 -or $compared[0].before_mean_ms -ne 3 -or $compared[0].after_mean_ms -ne 8 -or [Math]::Abs($compared[0].mean_change_percent - (500.0 / 3)) -gt 0.001) { throw 'Unexpected comparison.' }
    $missing = @($comparison.stages | Where-Object { $_.stage -eq 'update_total' })
    if ($missing.Count -ne 1 -or $null -ne $missing[0].after_mean_ms -or $null -ne $missing[0].mean_change_percent) { throw 'Missing stages must remain empty.' }
    Write-Output 'Frame diagnostics tests passed.'
} finally { Remove-Item -LiteralPath $fixture -Recurse -Force }
