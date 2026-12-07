#Requires -Version 7.0
[CmdletBinding()]
param([switch]$KeepOld, [switch]$Force, [switch]$RefreshEnv, [switch]$CheckReuse)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
Invoke-MhLocalBuild @PSBoundParameters
