#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidateSet('Native')][string]$Kind = 'Native',
    [ValidatePattern('\A([0-9a-fA-F]{40}|)\z')][string]$Commit = '',
    [string]$ArtifactPath = '',
    [string]$RunId = '',
    [string]$Repo = 'lllcc666/ruffle',
    [string]$ArtifactName = 'molehero-ruffle-native-v0.8.0-win64-compile-only',
    [ValidateRange(1, 32)][int]$Chunks = 12,
    [switch]$KeepOld
)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
Install-MhActionsBuild @PSBoundParameters
