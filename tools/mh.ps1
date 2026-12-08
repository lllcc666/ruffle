#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Mandatory, Position=0)][ValidateSet('logs','test','build','deliver','install','verify','env','doctor')][string]$Command,
    [int]$Session=1, [switch]$AllSessions, [switch]$Json,
    [switch]$Core, [switch]$Audio, [switch]$Wgpu, [switch]$Dx12, [Alias('Host')][switch]$HostTests, [switch]$Scripts, [switch]$All,
    [switch]$KeepOld, [switch]$Force, [switch]$RefreshEnv, [switch]$CheckReuse, [switch]$Refresh, [switch]$Profile,
    [string]$RunId, [string]$Commit, [string]$DeliverName, [string]$RuntimeDir, [string]$ClientDir,
    [switch]$LocalBuild, [switch]$RunTests, [switch]$SkipTests, [switch]$VerifyGameInputs, [switch]$Clean, [switch]$KeepOldRuntimes,
    [string]$Kind, [string]$ArtifactPath, [string]$Repo, [string]$ArtifactName, [int]$Chunks,
    [string]$Exe, [string]$RuntimeExe, [string]$RuntimeSha256, [string]$RuntimeLicense, [string]$UiHtml, [string]$WebLicense, [string]$WebNotice
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
$functions = @{ logs='Get-MhLogs'; build='Invoke-MhLocalBuild'; deliver='Invoke-MhDesktopDelivery'; install='Install-MhActionsBuild'; verify='Test-MhEmbeddedResources'; env='Import-MhDevEnv'; doctor='Get-MhDoctor'; test='Invoke-MhTests' }
if ($Command -eq 'doctor' -and $PSBoundParameters.Count -ne 1) { throw 'doctor accepts no parameters.' }
$target = $functions[$Command]
$allowed = (Get-Command $target).Parameters
$forward = @{}
foreach ($key in $PSBoundParameters.Keys) {
    if ($key -eq 'Command') { continue }
    if (!$allowed.ContainsKey($key) -or ($Command -eq 'env' -and $key -ne 'Refresh') -or ($Command -eq 'test' -and $key -notin @('Core','Audio','Wgpu','Dx12','HostTests','Scripts','All','RefreshEnv'))) { throw "Parameter -$key is not valid for $Command." }
    $forward[$key] = $PSBoundParameters[$key]
}
& $target @forward
