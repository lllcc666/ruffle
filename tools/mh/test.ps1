#Requires -Version 7.0
# MoleHero tooling: test layer. Dot-sourced by tools/mh.psm1; do not import directly.

function Get-MhChangedTestGroups {
    [CmdletBinding()]
    param([string[]]$Paths)
    $groups = [ordered]@{}
    foreach ($path in $Paths) {
        if (!$path) { continue }
        $p = ($path -replace '\\', '/').Trim()
        if ($p -like 'core/*') { $groups['Core'] = $true; $groups['Audio'] = $true }
        elseif ($p -like 'render/*') { $groups['Wgpu'] = $true }
        elseif ($p -like 'desktop/*') { $groups['Desktop'] = $true }
        elseif ($p -like 'launcher/*') { $groups['HostTests'] = $true }
        elseif ($p -like 'tools/*') { $groups['Scripts'] = $true }
    }
    return @($groups.Keys)
}

function Test-MhDocsOnlyChange {
    [CmdletBinding()]
    param([string[]]$Paths)
    $norm = @($Paths | Where-Object { $_ } | ForEach-Object { (([string]$_ -replace '\\', '/').Trim() -replace '^\./', '') })
    if (!$norm.Count) { return $false }
    foreach ($p in $norm) {
        if ($p -ieq 'AGENTS.md') { continue }
        if ($p -like 'docs/*') { continue }
        return $false
    }
    return $true
}

function Get-MhChangedPaths {
    $root = $script:Repo
    Push-Location -LiteralPath $root
    try {
        $rows = @(& git.exe status --porcelain=v1 -- . ':(exclude)build' 2>$null)
        $paths = @()
        foreach ($row in $rows) {
            if ($row.Length -lt 4) { continue }
            $entry = $row.Substring(3).Trim()
            $entry = $entry -replace '^.* -> ', ''
            $paths += $entry.Trim('"')
        }
        $paths += @(& git.exe diff --name-only HEAD -- . ':(exclude)build' 2>$null)
        return @($paths | Where-Object { $_ } | Sort-Object -Unique)
    } finally { Pop-Location }
}

function Invoke-MhTests {
    [CmdletBinding()]
    param(
        [switch]$Core, [switch]$Audio, [switch]$Wgpu, [switch]$Dx12, [switch]$HostTests,
        [switch]$Scripts, [switch]$All, [switch]$Desktop, [switch]$Changed, [switch]$RefreshEnv, [switch]$TouchChanged
    )
    $root = $script:Repo
    if ($Changed) {
        $paths = @(Get-MhChangedPaths)
        $groups = @(Get-MhChangedTestGroups -Paths $paths)
        if (!$groups.Count) {
            if (@(Get-MhChangedPaths).Count -gt 0 -and (Test-MhDocsOnlyChange -Paths $paths)) {
                Write-Output '仅文档改动，无需跑测试。'
                return
            }
            throw 'No changed file maps to a test group.'
        }
        Write-Output ('Changed test groups: ' + ($groups -join ', '))
        foreach ($group in $groups) {
            switch ($group) {
                'Core' { $Core = $true }
                'Audio' { $Audio = $true }
                'Wgpu' { $Wgpu = $true }
                'Desktop' { $Desktop = $true }
                'HostTests' { $HostTests = $true }
                'Scripts' { $Scripts = $true }
            }
        }
    }
    if (!$Core -and !$Audio -and !$Wgpu -and !$Dx12 -and !$HostTests -and !$Scripts -and !$All -and !$Desktop) { throw 'Select at least one test group.' }
    if ($All) { $Core = $true; $Audio = $true; $Wgpu = $true; $Dx12 = $true; $HostTests = $true; $Scripts = $true; $Desktop = $true }
    if ($Scripts) {
        foreach ($name in 'test-client-resources.ps1', 'test-frame-diagnostics.ps1', 'test-mh.ps1') { & (Join-Path $PSScriptRoot "../tests/$name"); if (!$?) { throw "Test failed: $name" } }
    }
    if ($HostTests) {
        foreach ($name in 'run-shell-paths-test.ps1', 'run-webview2-fixture.ps1', 'run-multiclients-test.ps1') { & (Join-Path $root "launcher/client/tests/$name"); if (!$?) { throw "Test failed: $name" } }
    }
    if ($Core -or $Audio -or $Wgpu -or $Dx12 -or $Desktop) {
        if ($TouchChanged) {
            $rsFiles = @(Get-MhChangedPaths | Where-Object { $_ -like '*.rs' })
            $touched = 0
            foreach ($rel in $rsFiles) {
                $full = Join-Path $root $rel
                if (Test-Path -LiteralPath $full -PathType Leaf) {
                    [IO.File]::SetLastWriteTimeUtc($full, [DateTime]::UtcNow)
                    $touched++
                }
            }
            Write-Output ('Touched ' + $touched + ' changed .rs file(s).')
        }
        Import-MhDevEnv -Refresh:$RefreshEnv | Out-Null
        Push-Location -LiteralPath $root
        try {
            $packages = @()
            if ($Core) { $packages += '-p', 'ruffle_core' }
            if ($Wgpu) { $packages += '-p', 'ruffle_render_wgpu' }
            if ($packages.Count) { & cargo.exe test --offline --locked @packages --lib; if ($LASTEXITCODE -ne 0) { throw 'Core or wgpu tests failed.' } }
            if ($Audio -and !$Core) { & cargo.exe test --offline --locked -p ruffle_core --lib audio; if ($LASTEXITCODE -ne 0) { throw 'Audio tests failed.' } }
            if ($Desktop) { & cargo.exe test --offline --locked -p ruffle_desktop; if ($LASTEXITCODE -ne 0) { throw 'Desktop tests failed.' } }
            if ($Dx12) {
                $previous = $env:WGPU_BACKEND; $env:WGPU_BACKEND = 'dx12'
                try { & cargo.exe test --offline --locked -p ruffle_render_wgpu --lib gpu_ -- --ignored; if ($LASTEXITCODE -ne 0) { throw 'DX12 tests failed.' } }
                finally { $env:WGPU_BACKEND = $previous }
            }
        } finally { Pop-Location }
    }
}
