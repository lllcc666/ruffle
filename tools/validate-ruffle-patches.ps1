#Requires -Version 7.0
param([switch]$KeepSource)
$ErrorActionPreference = 'Stop'
$recipeDir = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$buildDir = Join-Path $recipeDir 'build'
$work = Join-Path $buildDir 'ruffle-patch-check'
$finalWork = Join-Path $work 'source'
$upDir = 'ruffle-cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$src = Join-Path $finalWork $upDir
$upstreamTar = Join-Path $buildDir 'ruffle-upstream-cd4cb8f4.tar.gz'
$baseTar = Join-Path $buildDir 'ruffle-patch-base-cd4cb8f4.tar'
$baseList = Join-Path $buildDir 'ruffle-patch-base-cd4cb8f4.list'
function Remove-DirFast([string]$Path, [switch]$Small) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    if ($Small) { try { [IO.Directory]::Delete($Path, $true); return } catch {} }
    & cmd.exe /c rd /s /q "$Path" 2>$null
    if (Test-Path -LiteralPath $Path) { Remove-Item -LiteralPath $Path -Recurse -Force }
}
$m = [regex]::Match([IO.File]::ReadAllText((Join-Path $recipeDir 'tools/build-ruffle-native.ps1')), '(?s)\$requiredPatches\s*=\s*@\((.*?)\)')
if (-not $m.Success) { throw 'Cannot parse patch recipe' }
$patches = @([regex]::Matches($m.Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
$wfPatches = @([regex]::Matches([IO.File]::ReadAllText((Join-Path $recipeDir '.github/workflows/build-ruffle-native.yml')), '(?m)^\s*/(docs/ruffle-[^\s]+\.patch)\s*$') | ForEach-Object { $_.Groups[1].Value })
if ($patches.Count -lt 1 -or ($patches | Select-Object -Unique).Count -ne $patches.Count -or ($patches -join '|') -cne ($wfPatches -join '|')) { throw 'Invalid patch list or workflow/recipe mismatch' }
$sha = [Security.Cryptography.SHA256]::Create()
$before = @{}; $baseFiles = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
$created = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal); $patchPaths = [Collections.Generic.List[string]]::new()
try {
    foreach ($p in $patches) {
        $file = Join-Path $recipeDir $p
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing $p" }
        $bytes = [IO.File]::ReadAllBytes($file)
        if ([Array]::IndexOf($bytes, [byte]13) -ge 0) { throw "Non-LF patch: $p" }
        $before[$p] = [BitConverter]::ToString($sha.ComputeHash($bytes)); $patchPaths.Add($file)
        $prevNull = $false
        foreach ($line in ([Text.Encoding]::UTF8.GetString($bytes) -split '\n')) {
            if ($line -ceq '--- /dev/null') { $prevNull = $true; continue }
            if ($prevNull -and $line.StartsWith('+++ b/', [StringComparison]::Ordinal)) { [void]$created.Add($line.Substring(6)); $prevNull = $false; continue }
            $prevNull = $false
            if ($line.StartsWith('--- a/', [StringComparison]::Ordinal)) { $rel = $line.Substring(6); if (-not $created.Contains($rel)) { [void]$baseFiles.Add($rel) } }
        }
    }
    $upInfo = Get-Item -LiteralPath $upstreamTar
    $manifestText = "$($upInfo.Length):$($upInfo.LastWriteTimeUtc.Ticks)`n" + ($baseFiles -join "`n")
    if (-not (Test-Path -LiteralPath $baseTar -PathType Leaf) -or -not (Test-Path -LiteralPath $baseList -PathType Leaf) -or ([IO.File]::ReadAllText($baseList) -cne $manifestText)) {
        $tmp = Join-Path $buildDir '.patch-base-tmp'; Remove-DirFast $tmp -Small; [void][IO.Directory]::CreateDirectory($tmp)
        try {
            $membersFile = Join-Path $tmp 'members.txt'
            [IO.File]::WriteAllText($membersFile, (($baseFiles | ForEach-Object { "$upDir/$_" }) -join "`n"), [Text.UTF8Encoding]::new($false))
            & tar.exe -xzf $upstreamTar -C $tmp -T $membersFile; if ($LASTEXITCODE -ne 0) { throw 'Upstream selective extraction failed' }
            & tar.exe -cf $baseTar -C $tmp $upDir; if ($LASTEXITCODE -ne 0) { throw 'Mini base archive creation failed' }
            [IO.File]::WriteAllText($baseList, $manifestText, [Text.UTF8Encoding]::new($false))
        } finally { Remove-DirFast $tmp -Small }
    }
    $success = $false; $createdList = Join-Path $work 'created.list'; $oldCeiling = $env:GIT_CEILING_DIRECTORIES
    try {
        if ($KeepSource -and (Test-Path -LiteralPath (Join-Path $src 'Cargo.toml') -PathType Leaf)) {
            if (Test-Path -LiteralPath $createdList -PathType Leaf) {
                foreach ($rel in ([IO.File]::ReadAllLines($createdList))) { if ($rel -and (Test-Path -LiteralPath (Join-Path $src $rel) -PathType Leaf)) { [IO.File]::Delete((Join-Path $src $rel)) } }
            }
            & tar.exe -xf $baseTar -C $finalWork; if ($LASTEXITCODE -ne 0) { throw 'Fast base restore failed' }
        } else {
            Remove-DirFast $work -Small:(-not $KeepSource); [void][IO.Directory]::CreateDirectory($finalWork)
            if ($KeepSource) {
                & tar.exe -xzf $upstreamTar -C $finalWork --exclude="$upDir/tests/tests/swfs"; if ($LASTEXITCODE -ne 0) { throw 'Upstream extraction failed' }
                & git.exe -C $src init -q; if ($LASTEXITCODE -ne 0) { throw 'git init failed' }
            } else {
                & tar.exe -xf $baseTar -C $finalWork; if ($LASTEXITCODE -ne 0) { throw 'Mini base extraction failed' }
                $env:GIT_CEILING_DIRECTORIES = $finalWork
            }
        }
        if ($KeepSource) { [IO.File]::WriteAllLines($createdList, [string[]]@($created), [Text.UTF8Encoding]::new($false)) }
        & git.exe -C $src -c core.autocrlf=false apply -- @patchPaths 2>$null
        if ($LASTEXITCODE -eq 0) {
            foreach ($p in $patches) { Write-Output "APPLIED $p" }
        } else {
            & tar.exe -xf $baseTar -C $finalWork
            for ($i = 0; $i -lt $patches.Count; $i++) {
                & git.exe -C $src -c core.autocrlf=false apply -- $patchPaths[$i]
                if ($LASTEXITCODE -ne 0) { throw "git apply failed: $($patches[$i])" }
                Write-Output "APPLIED $($patches[$i])"
            }
        }
        for ($i = 0; $i -lt $patches.Count; $i++) {
            if ([BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($patchPaths[$i]))) -cne $before[$patches[$i]]) { throw "Patch changed during verification: $($patches[$i])" }
        }
        Write-Output "PATCHES_APPLIED=$($patches.Count)"; $success = $true
        if ($KeepSource) { Write-Output "SOURCE=$src" }
    } finally {
        $env:GIT_CEILING_DIRECTORIES = $oldCeiling
        if (-not $KeepSource -or -not $success) { Remove-DirFast $work -Small:(-not $KeepSource) }
    }
} finally { $sha.Dispose() }
