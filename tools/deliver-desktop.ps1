#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$RunId = '',
    [string]$Commit = '',
    [string]$DeliverName = '',
    [string]$RuntimeDir = '',
    [string]$ClientDir = 'D:\new-molehero\Client',
    [switch]$LocalBuild,
    [switch]$RunTests,
    [switch]$SkipTests, # Compatibility: tests are skipped by default.
    [switch]$VerifyGameInputs,
    [switch]$Clean,
    [switch]$KeepOldRuntimes
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
Invoke-MhDesktopDelivery @PSBoundParameters
