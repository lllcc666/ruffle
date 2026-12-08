#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$fixture = Join-Path $PSScriptRoot '.fixture-frame-diagnostics'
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
    $extraStages = @('avm2_frame', 'gc_step', 'weak_sweep', 'library_sweep', 'render_record', 'wgpu_submit')
    foreach ($stage in $extraStages) {
        $lines += "2026-12-06T10:00:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=$stage n=10 mean_ms=1 p95_ms=2 p99_ms=2.5 max_ms=3 discarded=0"
        $lines += "2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=$stage n=10 mean_ms=2 p95_ms=3 p99_ms=3.5 max_ms=4 discarded=0"
        $lines += "2026-12-06T10:00:00Z INFO ruffle: frame diagnostics: CPU player_id=2 stage=$stage n=10 mean_ms=1 p95_ms=2 p99_ms=2.5 max_ms=3 discarded=0"
        $lines += "2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=2 stage=$stage n=10 mean_ms=4 p95_ms=5 p99_ms=5.5 max_ms=6 discarded=0"
    }
    $lines = $lines -replace 'p95_ms=7 max_ms=10', 'p95_ms=7 p99_ms=8 max_ms=10'
    [IO.File]::WriteAllLines($log, $lines, [Text.UTF8Encoding]::new($false))
    $edgeLog = Join-Path $fixture 'edge.log'
    $edge = @(
        '2026-12-06T10:00:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=1 max_ms=5 discarded=0',
        '2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=1 p99_ms=2 max_ms=5 discarded=0',
        '2026-12-06T10:02:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=1 p99_ms=4 max_ms=5 discarded=0',
        '2026-12-06T10:03:00Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=1 max_ms=5 discarded=0',
        '2026-12-06T10:03:01Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=2 p99_ms=1 max_ms=5 discarded=0',
        '2026-12-06T10:03:02Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=2 p99_ms=6 max_ms=5 discarded=0',
        '2026-12-06T10:03:03Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=2 p99_ms=NaN max_ms=5 discarded=0',
        '2026-12-06T10:03:04Z INFO ruffle: frame diagnostics: CPU player_id=1 stage=edge n=10 mean_ms=1 p95_ms=2 p99_ms= max_ms=5 discarded=0',
        '2026-12-06T10:00:00Z INFO ruffle: frame diagnostics: CPU player_id=2 stage=edge n=10 mean_ms=0 p95_ms=0 p99_ms=0 max_ms=0 discarded=0',
        '2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=2 stage=edge n=10 mean_ms=0 p95_ms=0 p99_ms=0 max_ms=0 discarded=0',
        '2026-12-06T10:00:00Z INFO ruffle: frame diagnostics: CPU player_id=3 stage=edge n=10 mean_ms=1 p95_ms=2 max_ms=3 discarded=0',
        '2026-12-06T10:01:00Z INFO ruffle: frame diagnostics: CPU player_id=3 stage=edge n=10 mean_ms=1 p95_ms=2 max_ms=3 discarded=0'
    )
    [IO.File]::WriteAllLines($edgeLog, $edge, [Text.UTF8Encoding]::new($false))
    $tool = Join-Path $PSScriptRoot '../perf/summarize-frame-diagnostics.ps1'
    $result = & $tool -LogPath $log -Start '2026-12-06T18:00:00+08:00' -End '2026-12-06T18:04:00+08:00' -AsJson | ConvertFrom-Json
    if ($result.skipped_first_windows -ne 15 -or $result.skipped_discarded_windows -ne 1 -or $result.discarded_samples -ne 2 -or $result.malformed_rows -ne 1 -or @($result.stages).Count -ne 15) { throw 'Unexpected filtering counts.' }
    $render = @($result.stages | Where-Object { $_.player_id -eq 1 -and $_.stage -eq 'render_total' })
    if ($render.Count -ne 1 -or $render[0].windows -ne 2 -or $render[0].samples -ne 600 -or $render[0].mean_ms -ne 3 -or $render[0].median_window_p95_ms -ne 8 -or $render[0].max_ms -ne 20) { throw 'Unexpected render summary.' }
    $other = @($result.stages | Where-Object { $_.player_id -eq 2 -and $_.stage -eq 'render_total' })
    if ($other.Count -ne 1 -or $other[0].mean_ms -ne 8) { throw 'Player windows were mixed.' }
    $rejected = $false
    try { & $tool -LogPath $log -Start '2026-12-06T18:00:00' -End '2026-12-06T18:04:00+08:00' -AsJson | Out-Null } catch { $rejected = $true }
    if (!$rejected) { throw 'A time without a timezone was accepted.' }
    $compare = Join-Path $PSScriptRoot '../perf/compare-frame-diagnostics.ps1'
    $comparison = & $compare -BeforeLog $log -BeforeStart '2026-12-06T18:00:00+08:00' -BeforeEnd '2026-12-06T18:04:00+08:00' -BeforePlayerId 1 -AfterLog $log -AfterStart '2026-12-06T18:00:00+08:00' -AfterEnd '2026-12-06T18:04:00+08:00' -AfterPlayerId 2 -AsJson | ConvertFrom-Json
    $compared = @($comparison.stages | Where-Object { $_.stage -eq 'render_total' })
    if ($compared.Count -ne 1 -or $compared[0].before_mean_ms -ne 3 -or $compared[0].after_mean_ms -ne 8 -or [Math]::Abs($compared[0].mean_change_percent - (500.0 / 3)) -gt 0.001) { throw 'Unexpected comparison.' }
    $missing = @($comparison.stages | Where-Object { $_.stage -eq 'update_total' })
    if ($missing.Count -ne 1 -or $null -ne $missing[0].after_mean_ms -or $null -ne $missing[0].mean_change_percent) { throw 'Missing stages must remain empty.' }
    foreach ($stage in $extraStages) {
        $summary = @($result.stages | Where-Object { $_.player_id -eq 1 -and $_.stage -eq $stage })
        if ($summary.Count -ne 1 -or $summary[0].windows -ne 1 -or $summary[0].samples -ne 10 -or $summary[0].mean_ms -ne 2 -or $summary[0].median_window_p95_ms -ne 3 -or $summary[0].max_ms -ne 4) { throw "Unexpected summary for $stage." }
        $stageComparison = @($comparison.stages | Where-Object { $_.stage -eq $stage })
        if ($stageComparison.Count -ne 1 -or $stageComparison[0].before_mean_ms -ne 2 -or $stageComparison[0].after_mean_ms -ne 4 -or $stageComparison[0].mean_change_percent -ne 100) { throw "Unexpected comparison for $stage." }
    }
    $edgeResult = & $tool -LogPath $edgeLog -Start '2026-12-06T18:00:00+08:00' -End '2026-12-06T18:04:00+08:00' -AsJson | ConvertFrom-Json
    $edgeRow = @($edgeResult.stages | Where-Object { $_.player_id -eq 1 -and $_.stage -eq 'edge' })[0]
    if ($edgeResult.malformed_rows -ne 4 -or $edgeRow.windows -ne 3 -or $edgeRow.p99_windows -ne 2 -or $edgeRow.median_window_p99_ms -ne 3) { throw 'Mixed p99 windows or invalid bounds were processed incorrectly.' }
    $oldRow = @($edgeResult.stages | Where-Object { $_.player_id -eq 3 -and $_.stage -eq 'edge' })[0]
    if ($oldRow.p99_windows -ne 0 -or $null -ne $oldRow.median_window_p99_ms) { throw 'Old windows must have null p99.' }
    $edgeCompare = & $compare -BeforeLog $edgeLog -BeforeStart '2026-12-06T18:00:00+08:00' -BeforeEnd '2026-12-06T18:04:00+08:00' -BeforePlayerId 2 -AfterLog $edgeLog -AfterStart '2026-12-06T18:00:00+08:00' -AfterEnd '2026-12-06T18:04:00+08:00' -AfterPlayerId 1 -AsJson | ConvertFrom-Json
    $zeroCompare = @($edgeCompare.stages)[0]
    if ($zeroCompare.before_p99_windows -ne 1 -or $zeroCompare.after_p99_windows -ne 2 -or $null -ne $zeroCompare.p99_change_ms -or $null -ne $zeroCompare.p99_change_percent) { throw 'Zero p99 baseline must not yield a change.' }
    $missingP99 = @($comparison.stages | Where-Object { $_.stage -eq 'render_total' })[0]
    if ($missingP99.before_p99_windows -ne 1 -or $missingP99.before_median_window_p99_ms -ne 8 -or $missingP99.after_p99_windows -ne 0 -or $null -ne $missingP99.after_median_window_p99_ms -or $null -ne $missingP99.p99_change_ms -or $null -ne $missingP99.p99_change_percent) { throw 'Missing p99 comparison must remain empty.' }
    $p99Compare = @($comparison.stages | Where-Object { $_.stage -eq 'avm2_frame' })[0]
    if ($p99Compare.before_p99_windows -ne 1 -or $p99Compare.after_p99_windows -ne 1 -or $p99Compare.before_median_window_p99_ms -ne 3.5 -or $p99Compare.after_median_window_p99_ms -ne 5.5 -or $p99Compare.p99_change_ms -ne 2 -or [Math]::Abs($p99Compare.p99_change_percent - 57.1428571428571) -gt 0.001) { throw 'Incorrect p99 comparison.' }
    $rejected = $false
    try { & (Join-Path $repo 'tools/mh.ps1') deliver -Profile } catch { $rejected = $_.Exception.Message -like '*-Profile requires -LocalBuild*' }
    if (!$rejected) { throw 'Profile delivery without a local build was not rejected.' }
    Write-Output 'Frame diagnostics tests passed.'
} finally { Remove-Item -LiteralPath $fixture -Recurse -Force }
