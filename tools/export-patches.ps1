#Requires -Version 7.0
[CmdletBinding()]
param([ValidateRange(2, 6)][int[]]$Patches = @(2, 3, 4, 5, 6), [switch]$CheckOnly)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$src = Join-Path $repo 'build/ruffle-src'; $base = 'v0.8.0-base'
$index = Join-Path $repo 'build/.ruffle-export-index'
$locked = '26a5c4736e2124a051ab3bc29162bf4b6d8f95758fc932ef23fa1a24b849fd25'
if (-not (Test-Path -LiteralPath (Join-Path $src '.git') -PathType Container)) { throw 'Run sync-ruffle-worktree.ps1 first.' }
if (Test-Path -LiteralPath $index) { throw "Temporary index already exists: $index" }
$m = [regex]::Match([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'build-ruffle-native.ps1')), '(?s)\$requiredPatches\s*=\s*@\((.*?)\)')
if (-not $m.Success) { throw 'Cannot parse patch recipe.' }
$names = @([regex]::Matches($m.Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
if ($names.Count -ne 6 -or ($names | Select-Object -Unique).Count -ne 6) { throw 'Expected six unique patches.' }
$paths = @($names | ForEach-Object { Join-Path $repo $_ })
function Hash([byte[]]$Bytes) { [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($Bytes)).ToLowerInvariant() }
function Invoke-Git([string[]]$GitArgs) {
    & git.exe -C $src -c core.autocrlf=false -c core.quotepath=false --literal-pathspecs @GitArgs
    if ($LASTEXITCODE -ne 0) { throw "git failed ($LASTEXITCODE): $($GitArgs -join ' ')" }
}
function Get-GitBytes([string[]]$GitArgs, [byte[]]$InputBytes = $null) {
    $info = [Diagnostics.ProcessStartInfo]::new('git.exe')
    $info.UseShellExecute = $false; $info.RedirectStandardOutput = $true; $info.RedirectStandardError = $true
    $info.RedirectStandardInput = $null -ne $InputBytes
    foreach ($arg in (@('-C', $src, '-c', 'core.autocrlf=false', '-c', 'core.quotepath=false', '--literal-pathspecs') + $GitArgs)) { $info.ArgumentList.Add($arg) }
    $proc = [Diagnostics.Process]::Start($info); $out = [IO.MemoryStream]::new()
    try {
        $copy = $proc.StandardOutput.BaseStream.CopyToAsync($out); $err = $proc.StandardError.ReadToEndAsync()
        if ($null -ne $InputBytes) { $proc.StandardInput.BaseStream.Write($InputBytes); $proc.StandardInput.Close() }
        $proc.WaitForExit(); [void]$copy.GetAwaiter().GetResult(); $message = $err.GetAwaiter().GetResult()
        if ($proc.ExitCode -ne 0) { throw "git failed ($($proc.ExitCode)): $($GitArgs -join ' ') $message" }
        return ,$out.ToArray()
    } finally { $out.Dispose(); $proc.Dispose() }
}
function Route([string]$Path) {
    if ($Path -match '^desktop/') { return 2 }
    if ($Path -match '^core/src/(font[^/]*(/|$)|font\.rs$|display_object/edit_text(\.rs|/)|html/layout(\.rs|/))') { return 3 }
    if ($Path -match '^frontend-utils/' -or $Path -match '^core/src/(backend/audio(\.rs|/)|avm2[^/]*(/|$)|avm2\.rs$|(character|library|loader)(\.rs|/)|display_object\.rs$|display_object/(avm2_button|container|loader_display|movie_clip)(\.rs|/))') { return 4 }
    if ($Path -match '^core/src/((context|frame_lifecycle|player)(\.rs|/)|display_object/stage(\.rs|/))') { return 5 }
    if ($Path -match '^(core/src/bitmap/|render/)') { return 6 }
    throw "Unclassified changed file: $Path"
}
$patch1 = [IO.File]::ReadAllBytes($paths[0])
if ((Hash $patch1) -cne $locked) { throw 'Patch #01 SHA-256 mismatch; refusing to export.' }
$owners = @{}
for ($i = 2; $i -le 6; $i++) {
    foreach ($line in @(Invoke-Git @('apply', '--numstat', '--', $paths[$i - 1]))) {
        $parts = $line -split "\t", 3
        if ($parts.Count -ne 3 -or (Route $parts[2]) -ne $i) { throw ('Invalid path mapping in patch #{0}: {1}' -f $i, $line) }
        if ($owners.ContainsKey($parts[2])) { throw "Patches #$($owners[$parts[2]]) and #$i overlap: $($parts[2])" }
        $owners[$parts[2]] = $i
    }
}
$changed = @((Invoke-Git @('diff', '--name-only', '--no-renames', $base, '--')) + (Invoke-Git @('ls-files', '--others', '--exclude-standard')) | Select-Object -Unique)
$groups = @{}; foreach ($i in 2..6) { $groups[$i] = [Collections.Generic.List[string]]::new() }
foreach ($path in $changed) { if ($path) { $groups[(Route $path)].Add($path) } }
$priorIndex = $env:GIT_INDEX_FILE
try {
    $env:GIT_INDEX_FILE = $index
    Invoke-Git @('read-tree', $base) | Out-Null
    Invoke-Git @('apply', '--cached', '--', $paths[0]) | Out-Null
    $existing = @($changed | Where-Object { $_ -and (Test-Path -LiteralPath (Join-Path $src $_) -PathType Leaf) })
    if ($existing.Count) { Invoke-Git (@('add', '-N', '--') + $existing) | Out-Null }
    Invoke-Git @('diff', '--check', $base, '--') | Out-Null
    $result = @{}; $result[1] = $patch1
    foreach ($i in 2..6) {
        $files = $groups[$i].ToArray()
        if ($files.Count -eq 0) { $result[$i] = [byte[]]@(); continue }
        # Patch #02 is relative to the locked #01 index; other domains are relative to base.
        $argsList = @('diff', '--no-ext-diff', '--no-renames', '-U1', '--binary')
        if ($i -ne 2) { $argsList += $base }
        $result[$i] = Get-GitBytes ($argsList + @('--') + $files)
    }
    $table = [Collections.Generic.List[string]]::new()
    foreach ($i in 1..6) {
        $bytes = if ($i -eq 1 -or $i -in $Patches) { [byte[]]$result[$i] } else { [IO.File]::ReadAllBytes($paths[$i - 1]) }
        if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xef -and $bytes[1] -eq 0xbb -and $bytes[2] -eq 0xbf) { throw "Patch #$i has a BOM." }
        if ([Array]::IndexOf($bytes, [byte]13) -ge 0) { throw "Patch #$i is not LF-only." }
        $text = [Text.UTF8Encoding]::new($false, $true).GetString($bytes)
        if ($i -gt 1 -and $i -in $Patches -and $bytes.Length -eq 0) { throw "Patch #$i would be empty; the recipe requires six applicable patches." }
        $table.Add(('{0} {1,6} {2}' -f $names[$i - 1], ([regex]::Matches($text, '\n').Count), (Hash $bytes)))
    }
    if ((Hash ([IO.File]::ReadAllBytes($paths[0]))) -cne $locked) { throw 'Patch #01 changed during export.' }
    if (-not $CheckOnly) { foreach ($i in ($Patches | Sort-Object -Unique)) { [IO.File]::WriteAllBytes($paths[$i - 1], [byte[]]$result[$i]) } }
    $table | ForEach-Object { Write-Host $_ }
    Write-Host $(if ($CheckOnly) { 'CHECK_ONLY=1' } else { 'EXPORTED=' + (($Patches | Sort-Object -Unique) -join ',') })
} finally {
    $env:GIT_INDEX_FILE = $priorIndex
    if (Test-Path -LiteralPath $index) { [IO.File]::Delete($index) }
    if (Test-Path -LiteralPath "$index.lock") { [IO.File]::Delete("$index.lock") }
}
