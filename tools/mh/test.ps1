#Requires -Version 7.0
# MoleHero tooling: test layer. Dot-sourced by tools/mh.psm1; do not import directly.
if (!(Get-Command Import-MhDevEnv -ErrorAction SilentlyContinue)) { throw 'tools/mh/test.ps1 is a layer file; run via: pwsh -NoProfile -File tools/mh.ps1 test ... (e.g. mh.ps1 test -HostTests / -Scripts / -Changed).' }
try { $mhTestRepoReady = [bool]$script:Repo } catch { $mhTestRepoReady = $false }
if (!$mhTestRepoReady) { throw 'tools/mh/test.ps1 must be loaded via tools/mh.ps1; run: pwsh -NoProfile -File tools/mh.ps1 test ...' }
Remove-Variable mhTestRepoReady -ErrorAction SilentlyContinue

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
    $roots = @($script:Repo)
    try { $ruffleRepo = Get-MhRuffleRepo } catch { $ruffleRepo = $null }
    if ($ruffleRepo -and $ruffleRepo -ine $script:Repo -and (Test-Path -LiteralPath $ruffleRepo -PathType Container)) { $roots += $ruffleRepo }
    $paths = @()
    foreach ($root in $roots) {
        Push-Location -LiteralPath $root
        try {
            $rows = @(& git.exe status --porcelain=v1 -- . ':(exclude)build' 2>$null); $rowsExit = $LASTEXITCODE
            if ($rowsExit -ne 0) { continue }
            foreach ($row in $rows) {
                if ($row.Length -lt 4) { continue }
                $entry = $row.Substring(3).Trim()
                $entry = $entry -replace '^.* -> ', ''
                $paths += $entry.Trim('"')
            }
            $paths += @(& git.exe diff --name-only HEAD -- . ':(exclude)build' 2>$null)
        } finally { Pop-Location }
    }
    return @($paths | Where-Object { $_ } | Sort-Object -Unique)
}

function Invoke-MhHostTests {
    [CmdletBinding()]
    param([switch]$Sequential, [switch]$RefreshEnv)
    try { $root = $script:Repo } catch { $root = $null }
    if (!$root) { throw 'Invoke-MhHostTests must be loaded via tools/mh.ps1 (pwsh -NoProfile -File tools/mh.ps1 test -HostTests).' }
    Import-MhDevEnv -Refresh:$RefreshEnv | Out-Null
    $clCmd = Get-Command cl.exe -ErrorAction SilentlyContinue
    if ($clCmd) { $env:MH_HOST_CL = $clCmd.Source }
    $names = @('run-shell-paths-test.ps1', 'run-webview2-fixture.ps1', 'run-multiclients-test.ps1')
    if ($Sequential) {
        foreach ($name in $names) { & (Join-Path $root "launcher/client/tests/$name"); if (!$?) { throw "Test failed: $name" } }
        return
    }
    $pwsh = (Get-Process -Id $PID).Path
    $stamp = [Guid]::NewGuid().ToString('N')
    $captureDir = Join-Path ([IO.Path]::GetTempPath()) "mh-hosttests-$stamp"
    [void][IO.Directory]::CreateDirectory($captureDir)
    $procs = @()
    $watch = [Diagnostics.Stopwatch]::StartNew()
    try {
        foreach ($name in $names) {
            $safe = $name -replace '\.ps1$', ''
            $outFile = Join-Path $captureDir "$safe.out.txt"
            $errFile = Join-Path $captureDir "$safe.err.txt"
            $scriptPath = Join-Path $root "launcher/client/tests/$name"
            $proc = Start-Process -FilePath $pwsh -ArgumentList @('-NoProfile', '-File', $scriptPath) -RedirectStandardOutput $outFile -RedirectStandardError $errFile -PassThru -NoNewWindow
            $procs += [pscustomobject]@{ Name = $name; Proc = $proc; OutFile = $outFile; ErrFile = $errFile }
        }
        $failed = @()
        foreach ($j in $procs) {
            $j.Proc.WaitForExit()
            $code = $j.Proc.ExitCode
            Write-Host ("[{0}] exitCode={1}" -f $j.Name, $code)
            foreach ($capture in @($j.OutFile, $j.ErrFile)) {
                if (Test-Path -LiteralPath $capture -PathType Leaf) { $text = [IO.File]::ReadAllText($capture); if ($text) { Write-Host $text } }
            }
            if ($code -ne 0) { $failed += "$($j.Name) (exit $code)" }
        }
        Write-Host ("HostTests parallel elapsed: {0:N1}s" -f $watch.Elapsed.TotalSeconds)
        if ($failed.Count) { throw ('HostTests failed: ' + ($failed -join ', ')) }
    } finally {
        $watch.Stop()
        Remove-Item -LiteralPath $captureDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
function Invoke-MhTests {
    [CmdletBinding()]
    param(
        [switch]$Core, [switch]$Audio, [switch]$Wgpu, [switch]$Dx12, [switch]$HostTests,
        [switch]$Scripts, [switch]$All, [switch]$Desktop, [switch]$Changed, [switch]$RefreshEnv, [switch]$TouchChanged, [switch]$Sequential
    )
    if (!(Get-Command Get-MhChangedPaths -ErrorAction SilentlyContinue) -or !$script:Repo) {
        throw 'Invoke-MhTests must be loaded via tools/mh.ps1 (pwsh -NoProfile -File tools/mh.ps1 test ...); do not dot-source mh/test.ps1 directly.'
    }
    $root = $script:Repo
    if ($Changed) {
        $paths = @(Get-MhChangedPaths)
        $groups = @(Get-MhChangedTestGroups -Paths $paths)
        if (!$groups.Count) {
            if ($paths.Count -gt 0 -and (Test-MhDocsOnlyChange -Paths $paths)) {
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
        Invoke-MhHostTests -Sequential:$Sequential -RefreshEnv:$RefreshEnv
    }
    if ($Core -or $Audio -or $Wgpu -or $Dx12 -or $Desktop) {
        if ($TouchChanged) {
            $rsFiles = @(Get-MhChangedPaths | Where-Object { $_ -like '*.rs' })
            $touched = 0
            $ruffleRepo = Get-MhRuffleRepo
            foreach ($rel in $rsFiles) {
                $full = Join-Path $ruffleRepo $rel
                if (!(Test-Path -LiteralPath $full -PathType Leaf)) { $full = Join-Path $root $rel }
                if (Test-Path -LiteralPath $full -PathType Leaf) {
                    [IO.File]::SetLastWriteTimeUtc($full, [DateTime]::UtcNow)
                    $touched++
                }
            }
            Write-Output ('Touched ' + $touched + ' changed .rs file(s).')
        }
        Import-MhDevEnv -Refresh:$RefreshEnv | Out-Null
        $ruffleRepo = Get-MhRuffleRepo
        if (!(Test-Path -LiteralPath (Join-Path $ruffleRepo 'Cargo.toml') -PathType Leaf)) { throw "Ruffle engine Cargo.toml not found: $ruffleRepo (set MOLEHERO_RUFFLE_ROOT or create ../new-ruffle)." }
        Push-Location -LiteralPath $ruffleRepo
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
