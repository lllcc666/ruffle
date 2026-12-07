#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'mh.psm1') -Force
Invoke-MhNativeBuild
