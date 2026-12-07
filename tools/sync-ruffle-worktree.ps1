#Requires -Version 7.0
[CmdletBinding()]
param([ValidateRange(0, 6)][int]$ApplyUpTo = 6, [switch]$CleanSwitch)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$src = Join-Path $repo 'build/ruffle-src'
$tar = Join-Path $repo 'build/ruffle-upstream-cd4cb8f4.tar.gz'
$upDir = 'ruffle-cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$recipe = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'build-ruffle-native.ps1'))
$m = [regex]::Match($recipe, '(?s)\$requiredPatches\s*=\s*@\((.*?)\)')
if (-not $m.Success) { throw 'Cannot parse patch recipe.' }
$patches = @([regex]::Matches($m.Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
$workflow = [IO.File]::ReadAllText((Join-Path $repo '.github/workflows/build-ruffle-native.yml'))
$wfPatches = @([regex]::Matches($workflow, '(?m)^\s*/(docs/ruffle-[^\s]+\.patch)\s*$') | ForEach-Object { $_.Groups[1].Value })
if ($patches.Count -ne 6 -or ($patches | Select-Object -Unique).Count -ne 6 -or ($patches -join '|') -cne ($wfPatches -join '|')) { throw 'Invalid patch recipe or workflow mismatch.' }
if ($CleanSwitch -and $PSBoundParameters.ContainsKey('ApplyUpTo')) { throw 'Use either -CleanSwitch or -ApplyUpTo.' }
if ($CleanSwitch) { $ApplyUpTo = 0 }
function Git([string[]]$GitArgs) {
    & git.exe -C $src -c core.autocrlf=false @GitArgs
    if ($LASTEXITCODE -ne 0) { throw "git failed ($LASTEXITCODE): $($GitArgs -join ' ')" }
}
$watch = [Diagnostics.Stopwatch]::StartNew()
if (-not (Test-Path -LiteralPath (Join-Path $src '.git') -PathType Container)) {
    if (-not (Test-Path -LiteralPath $tar -PathType Leaf)) { throw "Missing cached upstream archive: $tar" }
    if ((Test-Path -LiteralPath $src) -and @(Get-ChildItem -LiteralPath $src -Force).Count) { throw "Refusing to initialize a nonempty non-Git directory: $src" }
    [void][IO.Directory]::CreateDirectory($src)
    & tar.exe -xzf $tar -C $src --strip-components=1 "--exclude=$upDir/tests/tests/swfs"
    if ($LASTEXITCODE -ne 0) { throw 'Upstream extraction failed; remove the incomplete source directory before retrying.' }
    Git @('init', '-q')
    Git @('config', '--local', 'core.autocrlf', 'false')
    Git @('config', '--local', 'core.longpaths', 'true')
    Git @('add', '-f', '-A')
    Git @('-c', 'user.name=Ruffle baseline', '-c', 'user.email=baseline@localhost', '-c', 'commit.gpgsign=false', 'commit', '-q', '-m', 'Upstream v0.8.0 baseline')
    Git @('tag', 'v0.8.0-base')
    Write-Host 'BASE_INITIALIZED=v0.8.0-base'
}
# Reset/reapply rewrites patched files. Restore their mtimes only if their bytes survived unchanged.
$times = @{}
$changed = @((Git @('diff', '--name-only', '--no-renames', 'v0.8.0-base', '--')) + (Git @('ls-files', '--others', '--exclude-standard')) | Select-Object -Unique)
foreach ($rel in $changed) {
    $path = Join-Path $src $rel
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        $file = Get-Item -LiteralPath $path
        $times[$rel] = @{ Time = $file.LastWriteTimeUtc; Hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash }
    }
}
Git @('reset', '--hard', 'v0.8.0-base') | Out-Host
Git @('clean', '-fd') | Out-Host
for ($i = 0; $i -lt $ApplyUpTo; $i++) {
    Git @('apply', '--', (Join-Path $repo $patches[$i]))
    Write-Host "APPLIED $($patches[$i])"
}
foreach ($rel in $times.Keys) {
    $path = Join-Path $src $rel; $before = $times[$rel]
    if ((Test-Path -LiteralPath $path -PathType Leaf) -and (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ceq $before.Hash) {
        [IO.File]::SetLastWriteTimeUtc($path, $before.Time)
    }
}
$watch.Stop()
Write-Host "SOURCE=$src"
Write-Host "PATCHES_APPLIED=$ApplyUpTo ELAPSED_SECONDS=$([Math]::Round($watch.Elapsed.TotalSeconds, 2))"
