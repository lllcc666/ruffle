#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$RuntimeExe, [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$RuntimeSha256, [Parameter(Mandatory)][string]$RuntimeLicense, [Parameter(Mandatory)][string]$UiHtml, [Parameter(Mandatory)][string]$WebLicense, [Parameter(Mandatory)][string]$WebNotice)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
Test-MhEmbeddedResources @PSBoundParameters
