#Requires -Version 7.0
# MoleHero tooling aggregate entry point.
#
# The implementation lives in tools/mh/*.ps1, one layer per responsibility:
#   env     - dev environment import, hashes, provenance/reuse checks, doctor
#   logs    - host.log/ruffle.log session extraction (mh.ps1 logs)
#   build   - local/native build drivers
#   deliver - desktop delivery and embedded-resource verification
#   test    - offline test groups (mh.ps1 test, including -Changed routing)
#   report  - cross-round frame/memory/hotspot analysis (mh.ps1 report)
#   gc      - whitelisted cleanup of verification EXEs, caches and temp files
#
# The layers are dot-sourced .ps1 files, not nested modules: PowerShell 7.6 no
# longer publishes functions from a dot-sourced .psm1 into the caller scope, so
# a .psm1 split would silently produce an empty module. Callers keep importing
# this file; nothing outside tools/ needs to know about the split.
Set-StrictMode -Version Latest
foreach ($part in @('env', 'logs', 'build', 'deliver', 'test', 'report', 'gc', 'handoff')) {
    $path = Join-Path $PSScriptRoot "mh/$part.ps1"
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing tooling layer: $path" }
    . $path
}

Export-ModuleMember -Function Import-MhDevEnv, Get-MhSha256, Get-MhRuffleRepo, Test-MhRuntimeReuse,
    Test-MhCmakeReuse, Get-MhBuildFingerprint, Get-MhLogs, Invoke-MhLocalBuild, Invoke-MhNativeBuild,
    Invoke-MhDesktopDelivery, Install-MhActionsBuild, Test-MhEmbeddedResources, Get-MhDoctor,
    Invoke-MhTests, Invoke-MhHostTests, Get-MhChangedTestGroups, Test-MhDocsOnlyChange, Invoke-MhReport, Invoke-MhGc, Get-MhGcPlan,
    Test-MhGcProtected, Get-MhHandoff
