#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Position=0)][ValidateSet('logs','test','build','deliver','install','verify','env','doctor','report','gc','handoff','help')][string]$Command = 'help',
    [switch]$Help,
    [int]$Session=1, [switch]$AllSessions, [switch]$Json,
    [switch]$Core, [switch]$Audio, [switch]$Wgpu, [switch]$Dx12, [Alias('Host')][switch]$HostTests, [switch]$Scripts, [switch]$All, [switch]$Desktop, [switch]$Changed,
    [switch]$KeepOld, [switch]$Force, [switch]$RefreshEnv, [switch]$CheckReuse, [switch]$Refresh, [switch]$Profile,
    [string]$RunId, [string]$Commit, [string]$DeliverName, [string]$RuntimeDir, [string]$ClientDir,
    [switch]$LocalBuild, [switch]$RunTests, [switch]$SkipTests, [switch]$VerifyGameInputs, [switch]$Clean, [switch]$KeepOldRuntimes,
    [string]$Kind, [string]$ArtifactPath, [string]$Repo, [string]$ArtifactName, [int]$Chunks,
    [string]$Exe, [string]$RuntimeExe, [string]$RuntimeSha256, [string]$RuntimeLicense, [string]$UiHtml, [string]$WebLicense, [string]$WebNotice,
    [Alias('Keep')][int]$KeepExes = 2, [string[]]$PinExe = @(), [switch]$RotateLogs, [switch]$Apply, [switch]$WhatIf,
    [int]$AlignSeconds = 71, [string]$SaveBaseline, [string]$CompareBaseline,
    [int]$Last = 0, [switch]$Timeline, [switch]$TouchChanged, [switch]$Sequential
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($Help) { $Command = 'help' }
if ($Command -eq 'help') {
    $helpText = @(
        'mh.ps1 - MoleHero tooling',
        '',
        'Subcommands (11):',
        '  handoff   10-second snapshot: git, deliverables, provenance, HANDOFF section 1, latest session',
        '  logs      host/ruffle log sessions (default: latest)',
        '  report    frame/memory report; -Last <N> multi-session table, -Timeline per-window curve',
        '  test      offline tests; -Changed routes by changed paths, -TouchChanged refreshes .rs mtimes',
        '  build     local/native build',
        '  deliver   desktop delivery (never overwrites an existing EXE)',
        '  install   install an Actions build',
        '  verify    verify embedded resources',
        '  env       import the dev environment',
        '  doctor    environment diagnosis (accepts no parameters)',
        '  gc        cleanup old verification EXEs and caches',
        '  help      this help (mh.ps1 help or mh.ps1 -Help)',
        '',
        'Common:',
        '  pwsh -NoProfile -File tools/mh.ps1 handoff',
        '  pwsh -NoProfile -File tools/mh.ps1 report -Last 4',
        '  pwsh -NoProfile -File tools/mh.ps1 report -Timeline',
        '  pwsh -NoProfile -File tools/mh.ps1 logs',
        '  pwsh -NoProfile -File tools/mh.ps1 test -Changed -TouchChanged',
        '  pwsh -NoProfile -File tools/mh.ps1 test -Scripts'
    )
    foreach ($helpLine in $helpText) { Write-Output $helpLine }
    return
}
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
$functions = @{
    logs='Get-MhLogs'; build='Invoke-MhLocalBuild'; deliver='Invoke-MhDesktopDelivery'; install='Install-MhActionsBuild'
    verify='Test-MhEmbeddedResources'; env='Import-MhDevEnv'; doctor='Get-MhDoctor'; test='Invoke-MhTests'
    report='Invoke-MhReport'; gc='Invoke-MhGc'; handoff='Get-MhHandoff'
}
if ($Command -eq 'doctor' -and $PSBoundParameters.Count -ne 1) { throw 'doctor accepts no parameters.' }
$target = $functions[$Command]
$allowed = (Get-Command $target).Parameters
# Per-command parameter surface: keeps typos from silently reaching the wrong layer.
$shape = @{
    test   = @('Core','Audio','Wgpu','Dx12','HostTests','Scripts','All','Desktop','Changed','RefreshEnv','TouchChanged','Sequential')
    report = @('Session','AlignSeconds','SaveBaseline','CompareBaseline','Json','Last','Timeline')
    handoff = @('Json')
    gc     = @('KeepExes','PinExe','RotateLogs','Apply','WhatIf','ClientDir')
    env    = @('Refresh')
    deliver = @($allowed.Keys) + @('KeepExes')
}
$keepExesAfterDeliver = 0
$forward = @{}
foreach ($key in $PSBoundParameters.Keys) {
    if ($key -eq 'Command') { continue }
    if ($Command -eq 'deliver' -and $key -eq 'KeepExes') { $keepExesAfterDeliver = [int]$PSBoundParameters[$key]; continue }
    $targetKey = if (($Command -eq 'report' -or $Command -eq 'handoff') -and $key -eq 'Json') { 'AsJson' } else { $key }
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
