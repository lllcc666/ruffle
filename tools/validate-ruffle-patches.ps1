param([switch]$KeepSource)

$ErrorActionPreference = 'Stop'
$recipeDir = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$buildDir = Join-Path $recipeDir 'build'
function Remove-DirFast([string]$Path) {
  if (-not (Test-Path -LiteralPath $Path)) { return }
  & cmd.exe /c rd /s /q "$Path" 2>$null
  if (Test-Path -LiteralPath $Path) { Remove-Item -LiteralPath $Path -Recurse -Force }
}
$work = Join-Path $buildDir 'ruffle-patch-check'
Remove-DirFast $work
New-Item -ItemType Directory -Path $work | Out-Null
$success = $false
try {
$finalWork = Join-Path $work 'source'
if (Test-Path -LiteralPath $finalWork) { throw 'Final verification directory already exists' }
New-Item -ItemType Directory -Path $finalWork | Out-Null
& tar.exe -xzf (Join-Path $buildDir 'ruffle-upstream-cd4cb8f4.tar.gz') -C $finalWork
if ($LASTEXITCODE -ne 0) { throw 'Upstream extraction failed' }
$src = Join-Path $finalWork 'ruffle-cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
& git.exe -C $src init -q
if ($LASTEXITCODE -ne 0) { throw 'git init failed' }
if (-not (Test-Path -LiteralPath $src -PathType Container)) { throw 'Missing prepared upstream source' }
$recipeText = [IO.File]::ReadAllText((Join-Path $recipeDir 'tools/build-ruffle-native.ps1'))
$match = [regex]::Match($recipeText, '(?s)\$requiredPatches\s*=\s*@\((.*?)\)')
if (-not $match.Success) { throw 'Cannot parse patch recipe' }
$patches = @([regex]::Matches($match.Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
if ($patches.Count -lt 1 -or ($patches | Select-Object -Unique).Count -ne $patches.Count) { throw 'Invalid patch list' }
$workflowText = [IO.File]::ReadAllText((Join-Path $recipeDir '.github/workflows/build-ruffle-native.yml'))
$workflowPatches = @([regex]::Matches($workflowText, '(?m)^\s*/(docs/ruffle-[^\s]+\.patch)\s*$') | ForEach-Object { $_.Groups[1].Value })
if (($patches -join '|') -cne ($workflowPatches -join '|')) { throw 'Workflow and patch recipe differ' }
$before = @{}
foreach ($patch in $patches) { $before[$patch] = (Get-FileHash -LiteralPath (Join-Path $recipeDir $patch) -Algorithm SHA256).Hash }
foreach ($patch in $patches) {
  $file = Join-Path $recipeDir $patch
  if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing $patch" }
  if ([Array]::IndexOf([IO.File]::ReadAllBytes($file), [byte]13) -ge 0) { throw "Non-LF patch: $patch" }
  & git.exe -C $src -c core.autocrlf=false apply --check -- $file
  if ($LASTEXITCODE -ne 0) { throw "git apply --check failed: $patch" }
  & git.exe -C $src -c core.autocrlf=false apply -- $file
  if ($LASTEXITCODE -ne 0) { throw "git apply failed: $patch" }
  Write-Output "APPLIED $patch"
}
foreach ($patch in $patches) { if ((Get-FileHash -LiteralPath (Join-Path $recipeDir $patch) -Algorithm SHA256).Hash -cne $before[$patch]) { throw "Patch changed during verification: $patch" } }
Write-Output "PATCHES_APPLIED=$($patches.Count)"
$success = $true
if ($KeepSource) { Write-Output "SOURCE=$src" }
} finally {
  if (-not $KeepSource -or -not $success) {
    Remove-DirFast $work
  }
}
