#Requires -Version 7.0
[CmdletBinding()]
param([Parameter(Mandatory)][int]$RootProcessId, [Parameter(Mandatory)][string]$OutputPath, [ValidateRange(1, 86400)][int]$DurationSeconds = 60, [ValidateRange(250, 60000)][int]$IntervalMilliseconds = 1000, [switch]$Force)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
if ((Test-Path -LiteralPath $OutputPath) -and !$Force) { throw '输出文件已存在；指定其他文件，或明确使用 -Force 覆盖。' }
$rootStart = (Get-Process -Id $RootProcessId -ErrorAction Stop).StartTime.ToUniversalTime().Ticks
$prev = @{}; $prevT = $null; $totCpu = 0.0; $totDt = 0.0; $rootExited = $false
$clock = [Diagnostics.Stopwatch]::StartNew(); $samples = [Collections.Generic.List[object]]::new()
while ($true) {
    $kids = @{}
    foreach ($e in (Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId)) {
        $p = [int]$e.ParentProcessId; if (!$kids.ContainsKey($p)) { $kids[$p] = [Collections.Generic.List[int]]::new() }
        $kids[$p].Add([int]$e.ProcessId)
    }
    $ids = [Collections.Generic.HashSet[int]]::new([int[]]@($RootProcessId)); $q = [Collections.Generic.Queue[int]]::new([int[]]@($RootProcessId))
    while ($q.Count -gt 0) { $p = $q.Dequeue(); if ($kids.ContainsKey($p)) { foreach ($c in $kids[$p]) { if ($ids.Add($c)) { $q.Enqueue($c) } } } }
    $procs = @(Get-Process -Id @($ids) -ErrorAction SilentlyContinue); $now = $clock.Elapsed.TotalSeconds
    $cur = @{}; $cpu = 0.0; $ws = 0.0; $pm = 0.0; $fresh = 0; $unread = 0; $found = $false
    foreach ($pr in $procs) {
        try {
            $st = $pr.StartTime.ToUniversalTime().Ticks; if ($pr.Id -eq $RootProcessId -and $st -eq $rootStart) { $found = $true }
            $k = "$($pr.Id)/$st"; $t = $pr.TotalProcessorTime.TotalSeconds; $cur[$k] = $t
            if ($prev.ContainsKey($k)) { $cpu += [Math]::Max(0, $t - $prev[$k]) } else { $fresh++ }
            $ws += $pr.WorkingSet64; $pm += $pr.PrivateMemorySize64
        } catch { $unread++ }
    }
    if (!$found) { $rootExited = $true; break }
    $dt = if ($null -ne $prevT -and $now -gt $prevT) { $now - $prevT } else { $null }
    $pct = if ($null -ne $dt) { $totCpu += $cpu; $totDt += $dt; 100 * $cpu / $dt } else { $null }
    $samples.Add([pscustomobject]@{
        timestamp_utc=[DateTimeOffset]::UtcNow.ToString('o'); elapsed_seconds=[Math]::Round($now, 3)
        interval_seconds=if ($null -eq $dt) { $null } else { [Math]::Round($dt, 3) }; processes=$cur.Count
        cpu_percent_one_core=if ($null -eq $pct) { $null } else { [Math]::Round($pct, 2) }
        working_set_mib=[Math]::Round($ws / 1MB, 2); private_commit_mib=[Math]::Round($pm / 1MB, 2)
        new_processes=$fresh; unreadable_processes=$unread + ($ids.Count - $procs.Count)
    })
    $prev = $cur; $prevT = $now
    if ($now -ge $DurationSeconds) { break }
    Start-Sleep -Milliseconds $IntervalMilliseconds
}
if ($samples.Count -eq 0) { throw '未取得任何样本；目标可能已经退出。' }
$samples | Export-Csv -LiteralPath $OutputPath -NoTypeInformation -Encoding utf8 -Force:$Force
$mean = if ($totDt -gt 0) { [Math]::Round(100 * $totCpu / $totDt, 2) } else { $null }
Write-Output "采样完成：$($samples.Count) 条；目标提前退出=$rootExited；文件：$OutputPath"
Write-Output "CPU 平均=$mean%（100% 表示一个逻辑核心）；工作集峰值=$(($samples | Measure-Object working_set_mib -Maximum).Maximum) MiB；私有提交峰值=$(($samples | Measure-Object private_commit_mib -Maximum).Maximum) MiB。"
Write-Output '进程间共享工作集会重复计数；采样间隙启动并退出的进程可能漏计，未必覆盖 WebView2 共享进程或 GPU 显存。'
