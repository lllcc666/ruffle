#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory, Position=0)][ValidateSet('logs','test','build','deliver','install','verify','env','doctor','report','gc')][string]$Command,
    [int]$Session=1, [switch]$AllSessions, [switch]$Json,
    [switch]$Core, [switch]$Audio, [switch]$Wgpu, [switch]$Dx12, [Alias('Host')][switch]$HostTests, [switch]$Scripts, [switch]$All, [switch]$Desktop, [switch]$Changed,
    [switch]$KeepOld, [switch]$Force, [switch]$RefreshEnv, [switch]$CheckReuse, [switch]$Refresh, [switch]$Profile,
    [string]$RunId, [string]$Commit, [string]$DeliverName, [string]$RuntimeDir, [string]$ClientDir,
    [switch]$LocalBuild, [switch]$RunTests, [switch]$SkipTests, [switch]$VerifyGameInputs, [switch]$Clean, [switch]$KeepOldRuntimes,
    [string]$Kind, [string]$ArtifactPath, [string]$Repo, [string]$ArtifactName, [int]$Chunks,
    [string]$Exe, [string]$RuntimeExe, [string]$RuntimeSha256, [string]$RuntimeLicense, [string]$UiHtml, [string]$WebLicense, [string]$WebNotice,
    [Alias('Keep')][int]$KeepExes = 2, [string[]]$PinExe = @(), [switch]$RotateLogs, [switch]$Apply, [switch]$WhatIf,
    [int]$AlignSeconds = 71, [string]$SaveBaseline, [string]$CompareBaseline
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
$functions = @{
    logs='Get-MhLogs'; build='Invoke-MhLocalBuild'; deliver='Invoke-MhDesktopDelivery'; install='Install-MhActionsBuild'
    verify='Test-MhEmbeddedResources'; env='Import-MhDevEnv'; doctor='Get-MhDoctor'; test='Invoke-MhTests'
    report='Invoke-MhReport'; gc='Invoke-MhGc'
}
if ($Command -eq 'doctor' -and $PSBoundParameters.Count -ne 1) { throw 'doctor accepts no parameters.' }
$target = $functions[$Command]
$allowed = (Get-Command $target).Parameters
# Per-command parameter surface: keeps typos from silently reaching the wrong layer.
$shape = @{
    test   = @('Core','Audio','Wgpu','Dx12','HostTests','Scripts','All','Desktop','Changed','RefreshEnv')
    report = @('Session','AlignSeconds','SaveBaseline','CompareBaseline','Json')
    gc     = @('KeepExes','PinExe','RotateLogs','Apply','WhatIf','ClientDir')
    env    = @('Refresh')
    deliver = @($allowed.Keys) + @('KeepExes')
}
$keepExesAfterDeliver = 0
$forward = @{}
foreach ($key in $PSBoundParameters.Keys) {
    if ($key -eq 'Command') { continue }
    if ($Command -eq 'deliver' -and $key -eq 'KeepExes') { $keepExesAfterDeliver = [int]$PSBoundParameters[$key]; continue }
    $targetKey = if ($Command -eq 'report' -and $key -eq 'Json') { 'AsJson' } else { $key }
    if ($shape.ContainsKey($Command)) {
        if ($key -notin $shape[$Command]) { throw "Parameter -$key is not valid for $Command." }
    } elseif (!$allowed.ContainsKey($targetKey)) {
        throw "Parameter -$key is not valid for $Command."
    }
    if (!$allowed.ContainsKey($targetKey)) { throw "Parameter -$key is not valid for $Command." }
    $forward[$targetKey] = $PSBoundParameters[$key]
}
& $target @forward
if ($Command -eq 'deliver' -and $keepExesAfterDeliver -gt 0 -and $LASTEXITCODE -eq 0) {
    Invoke-MhGc -Apply -KeepExes $keepExesAfterDeliver
}
