#Requires -Version 7.0
[CmdletBinding(PositionalBinding = $false)]
param(
    [string[]]$Packages = @('ruffle_core', 'ruffle_render_wgpu'),
    [switch]$Test,
    [switch]$GpuTest,
    [switch]$AllTests,
    [string]$TestFilter = '',
    [switch]$NoOffline,
    [switch]$KeepSource,
    [switch]$SyncPatches,
    [hashtable]$AddFiles = @{}
)
$ErrorActionPreference = 'Stop'
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$upDir = 'ruffle-cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$patchWork = Join-Path $repoRoot 'build/ruffle-patch-check'
$srcRoot = Join-Path $patchWork "source/$upDir"
$rustBin = 'D:\Rust\.cargo\bin'; $rustupHome = Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6\rustup'

if ($SyncPatches) {
    if (-not (Test-Path -LiteralPath $srcRoot -PathType Container)) { throw "Missing patched source tree: $srcRoot (run with -KeepSource first)" }
    $upTar = Join-Path $repoRoot 'build/ruffle-upstream-cd4cb8f4.tar.gz'
    $m = [regex]::Match([IO.File]::ReadAllText((Join-Path $repoRoot 'tools/build-ruffle-native.ps1')), '(?s)\$requiredPatches\s*=\s*@\((.*?)\)')
    $patches = @([regex]::Matches($m.Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
    $tmp = Join-Path $repoRoot 'build/.sync-patches-tmp'
    if (Test-Path -LiteralPath $tmp) { & cmd.exe /c rd /s /q "$tmp" 2>$null }
    [void][IO.Directory]::CreateDirectory($tmp)
    try {
        # Auto-derive exact file ownership from existing patches so no file can ever be dropped.
        $owners = [ordered]@{}; $allBase = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
        $createdAll = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
        foreach ($p in $patches) {
            $txt = [IO.File]::ReadAllText((Join-Path $repoRoot $p))
            $files = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
            $prevNull = $false
            foreach ($line in ($txt -split '\r?\n')) {
                if ($line -ceq '--- /dev/null') { $prevNull = $true; continue }
                if ($prevNull -and $line.StartsWith('+++ b/')) { $rel = $line.Substring(6); [void]$files.Add($rel); [void]$createdAll.Add($rel); $prevNull = $false; continue }
                $prevNull = $false
                if ($line -match '^diff --git a/(.+) b/(.+)$') { [void]$files.Add($Matches[2]); if (-not $createdAll.Contains($Matches[2])) { [void]$allBase.Add($Matches[2]) } }
            }
            if ($AddFiles.ContainsKey($p)) { foreach ($f in $AddFiles[$p]) { [void]$files.Add($f); if (-not (Test-Path -LiteralPath (Join-Path $srcRoot $f))) { throw "AddFile missing: $f" } } }
            $owners[$p] = @($files)
        }
        foreach ($c in $createdAll) { [void]$allBase.Remove($c) }
        $members = Join-Path $tmp 'members.txt'
        [IO.File]::WriteAllText($members, (($allBase | ForEach-Object { "$upDir/$_" }) -join "`n"), [Text.UTF8Encoding]::new($false))
        & tar.exe -xzf $upTar -C $tmp -T $members; if ($LASTEXITCODE -ne 0) { throw 'Upstream selective extract failed' }
        $gitDir = Join-Path $tmp $upDir
        & git.exe -C $gitDir init -q; & git.exe -C $gitDir -c core.autocrlf=false -c user.name=sync -c user.email=sync@local add -A
        & git.exe -C $gitDir -c core.autocrlf=false -c user.name=sync -c user.email=sync@local commit -q -m base
        for ($pi = 0; $pi -lt $patches.Count; $pi++) {
            $p = $patches[$pi]; $patchFull = Join-Path $repoRoot $p; $flist = $owners[$p]
            & git.exe -C $gitDir -c core.autocrlf=false apply --whitespace=nowarn $patchFull; if ($LASTEXITCODE -ne 0) { throw "git apply failed for $p" }
            $changed = $false
            if ($pi -gt 0) {
                foreach ($f in $flist) {
                    $a = Join-Path $gitDir $f; $b = Join-Path $srcRoot $f
                    if (-not (Test-Path -LiteralPath $a) -or -not [Linq.Enumerable]::SequenceEqual([IO.File]::ReadAllBytes($a), [IO.File]::ReadAllBytes($b))) { $changed = $true; break }
                }
            }
            if ($changed) {
                & git.exe -C $gitDir reset -q --hard HEAD; & git.exe -C $gitDir clean -q -fd
                foreach ($f in $flist) {
                    $dst = Join-Path $gitDir $f; [void][IO.Directory]::CreateDirectory((Split-Path -Parent $dst))
                    [IO.File]::Copy((Join-Path $srcRoot $f), $dst, $true)
                }
                & git.exe -C $gitDir -c core.autocrlf=false add -N -- @flist
                $diff = @(& git.exe -C $gitDir -c core.autocrlf=false diff --no-ext-diff -- @flist)
                if ($LASTEXITCODE -ne 0) { throw "git diff failed for $p" }
                $outText = ((($diff -join "`n") + "`n") -replace "`r`n", "`n")
                [IO.File]::WriteAllText($patchFull, $outText, [Text.UTF8Encoding]::new($false))
                Write-Output "SYNCED $p ($($flist.Count) files, $($outText.Length) chars)"
            } else { Write-Output "UNCHANGED $p" }
            & git.exe -C $gitDir -c core.autocrlf=false add -A
            & git.exe -C $gitDir -c core.autocrlf=false -c user.name=sync -c user.email=sync@local commit -q -m $p --allow-empty
        }
    } finally { if (Test-Path -LiteralPath $tmp) { & cmd.exe /c rd /s /q "$tmp" 2>$null } }
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'validate-ruffle-patches.ps1') -KeepSource:$KeepSource
    if ($LASTEXITCODE -ne 0) { throw "Post-sync validation failed: $LASTEXITCODE" }
    return
}

if (-not (Test-Path -LiteralPath (Join-Path $rustBin 'cargo.exe') -PathType Leaf)) { throw "Missing cargo.exe under $rustBin" }
if (-not (Test-Path -LiteralPath $rustupHome -PathType Container)) { throw "Missing local Rust toolchain under $rustupHome" }
$ok = $false
try {
    & pwsh -NoProfile -File (Join-Path $PSScriptRoot 'validate-ruffle-patches.ps1') -KeepSource
    if ($LASTEXITCODE -ne 0) { throw "validate-ruffle-patches.ps1 failed: $LASTEXITCODE" }
    $env:RUSTUP_HOME = $rustupHome; $env:CARGO_HOME = Join-Path $repoRoot 'build/ruffle-cargo-home'
    $env:CARGO_TARGET_DIR = Join-Path $repoRoot 'build/ruffle-final-fresh-check'; $env:PATH = "$rustBin;$env:PATH"
    $tc = ((& (Join-Path $rustBin 'rustup.exe') toolchain list | Select-Object -First 1) -replace '\s.*$', '').Trim()
    $baseArgs = [Collections.Generic.List[string]]::new()
    if (-not $NoOffline) { $baseArgs.Add('--offline') }; $baseArgs.Add('--locked')
    $pkgs = @($Packages | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    Push-Location -LiteralPath $srcRoot
    try {
        $runCargo = { param([string[]]$a) & (Join-Path $rustBin 'rustup.exe') run $tc cargo @a; if ($LASTEXITCODE -ne 0) { throw "cargo $($a[0]) failed: $LASTEXITCODE" } }
        if ($AllTests -or $GpuTest) {
            if ($AllTests) { & $runCargo (@('test') + $baseArgs + @('-p', 'ruffle_render_wgpu', '--lib')) }
            & $runCargo (@('test') + $baseArgs + @('-p', 'ruffle_render_wgpu', '--lib', '--', '--ignored', '--test-threads=1'))
        } else {
            $a = [Collections.Generic.List[string]]::new(); $a.Add($(if ($Test) { 'test' } else { 'check' })); $a.AddRange($baseArgs)
            foreach ($pkg in $pkgs) { $a.Add('-p'); $a.Add($pkg) }
            if ($Test -and $TestFilter) { $a.Add($TestFilter) }
            & $runCargo $a.ToArray()
        }
    } finally { Pop-Location }
    Write-Output "LOCAL_CHECK_OK=true TOOLCHAIN=$tc"
    $ok = $true
} finally {
    if (-not $KeepSource -or -not $ok) {
        if (Test-Path -LiteralPath $patchWork) { & cmd.exe /c rd /s /q "$patchWork" 2>$null; if (Test-Path -LiteralPath $patchWork) { Remove-Item -LiteralPath $patchWork -Recurse -Force } }
    }
}
