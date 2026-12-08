#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$fixture = Join-Path $PSScriptRoot '.fixture-client-resources'
if (Test-Path -LiteralPath $fixture) { throw "Test directory already exists: $fixture" }
New-Item -ItemType Directory -Path $fixture | Out-Null
$child = $null
try {
    $child = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList '-NoProfile -Command "Start-Sleep -Seconds 12"' -WindowStyle Hidden -PassThru
    $csv = Join-Path $fixture 'metrics.csv'
    & (Join-Path $PSScriptRoot '../perf/sample-client-resources.ps1') -RootProcessId $PID -OutputPath $csv -DurationSeconds 3 -IntervalMilliseconds 500 | Out-Null
    $rows = @(Import-Csv -LiteralPath $csv)
    if ($rows.Count -lt 2 -or @($rows | Where-Object { [int]$_.processes -ge 2 }).Count -eq 0) { throw 'Process tree or sample count was not recorded.' }
    if ($rows[0].cpu_percent_one_core -ne '' -or @($rows | Select-Object -Skip 1 | Where-Object { $_.cpu_percent_one_core -ne '' -and [double]$_.cpu_percent_one_core -ge 0 }).Count -eq 0) { throw 'CPU delta was not recorded correctly.' }
    if (@($rows | Where-Object { [double]$_.working_set_mib -gt 0 -and [double]$_.private_commit_mib -gt 0 }).Count -eq 0) { throw 'Memory samples are missing.' }
    $rejected = $false
    try { & (Join-Path $PSScriptRoot '../perf/sample-client-resources.ps1') -RootProcessId $PID -OutputPath $csv -DurationSeconds 1 | Out-Null } catch { $rejected = $true }
    if (!$rejected) { throw 'Existing file should require an explicit overwrite.' }
    Write-Output 'Client resource sampling tests passed.'
} finally {
    if ($null -ne $child -and !$child.HasExited) { Stop-Process -Id $child.Id -Force }
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
