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
$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; Set-StrictMode -Version Latest
if (-not $IsWindows -or $PWD.Provider.Name -ne 'FileSystem') { throw 'Use PowerShell 7 on Windows from a file-system location.' }
if (-not $RunId -and (-not $Commit -or -not $ArtifactPath)) { throw 'Specify either -RunId <id> (parallel download) or -Commit <40-hex> -ArtifactPath <path>.' }
Add-Type -AssemblyName System.IO.Compression.FileSystem, System.Net.Http
$exeName = 'ruffle-molehero-native-v0.8.0-win64.exe'; $manifestName = 'native-build-provenance.txt'; $maxExeBytes = 256MB; $maxManifestBytes = 64KB
function Assert-NoReparse([string]$p) { if ((Test-Path -LiteralPath $p) -and ([IO.File]::GetAttributes($p) -band ([IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Device)) -ne 0) { throw "Reparse points/devices disallowed: $p" } }
function Get-Sha256([string]$p) { (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() }

$project = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot)); Assert-NoReparse $project
$downloadedZip = $null
try {
    if ($RunId -and -not $ArtifactPath) {
        $token = (& gh auth token).Trim(); if ($LASTEXITCODE -ne 0 -or -not $token) { throw 'gh auth token failed.' }
        $gh = [Net.Http.HttpClient]::new([Net.Http.HttpClientHandler]@{ AllowAutoRedirect = $false })
        $dl = [Net.Http.HttpClient]::new([Net.Http.SocketsHttpHandler]@{ MaxConnectionsPerServer = $Chunks }); $dl.Timeout = [TimeSpan]::FromSeconds(180)
        try {
            $gh.DefaultRequestHeaders.UserAgent.ParseAdd('MoleHeroInstaller/1.0')
            $gh.DefaultRequestHeaders.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $token)
            $gh.DefaultRequestHeaders.Accept.ParseAdd('application/vnd.github+json')
            $run = ($gh.GetStringAsync("https://api.github.com/repos/$Repo/actions/runs/$RunId").GetAwaiter().GetResult() | ConvertFrom-Json)
            if (-not $Commit) { $Commit = $run.head_sha } elseif ($Commit -ine $run.head_sha) { throw "Run $RunId head_sha $($run.head_sha) != $Commit" }
            $arts = ($gh.GetStringAsync("https://api.github.com/repos/$Repo/actions/runs/$RunId/artifacts").GetAwaiter().GetResult() | ConvertFrom-Json).artifacts
            $art = $arts | Where-Object { $_.name -ceq $ArtifactName } | Select-Object -First 1
            if (-not $art) { throw "Artifact '$ArtifactName' not found in run $RunId." }
            $resp = $gh.GetAsync("https://api.github.com/repos/$Repo/actions/artifacts/$($art.id)/zip").GetAwaiter().GetResult()
            try { $loc = $resp.Headers.Location; if (-not $loc) { throw "Missing redirect Location (HTTP $([int]$resp.StatusCode))." } } finally { $resp.Dispose() }
            $size = [long]$art.size_in_bytes; $n = [Math]::Min($Chunks, [Math]::Max(1, [int][Math]::Ceiling($size / 512KB)))
            $chunk = [long][Math]::Ceiling($size / [double]$n); $resTasks = [Collections.Generic.List[Threading.Tasks.Task[Net.Http.HttpResponseMessage]]]::new()
            for ($i = 0; $i -lt $n; $i++) {
                $s = $i * $chunk; if ($s -ge $size) { break }; $e = [Math]::Min($size - 1, $s + $chunk - 1)
                $req = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::Get, $loc)
                $req.Version = [Version]::new(1, 1); $req.VersionPolicy = [Net.Http.HttpVersionPolicy]::RequestVersionExact
                $req.Headers.Range = [Net.Http.Headers.RangeHeaderValue]::new($s, $e)
                $resTasks.Add($dl.SendAsync($req, [Net.Http.HttpCompletionOption]::ResponseContentRead))
            }
            $resps = [Threading.Tasks.Task]::WhenAll($resTasks).GetAwaiter().GetResult()
            $downloadedZip = Join-Path $project "build/.art-$RunId-$([Guid]::NewGuid().ToString('N')).zip"
            [void][IO.Directory]::CreateDirectory((Split-Path -Parent $downloadedZip))
            $out = [IO.File]::Create($downloadedZip)
            try {
                foreach ($r in $resps) {
                    try { [void]$r.EnsureSuccessStatusCode(); $bytes = $r.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult(); $out.Write($bytes, 0, $bytes.Length) } finally { $r.Dispose() }
                }
            } finally { $out.Dispose() }
            if ($art.PSObject.Properties['digest'] -and $art.digest -match '^sha256:([0-9a-fA-F]{64})$') {
                if ((Get-Sha256 $downloadedZip) -cne $Matches[1].ToLowerInvariant()) { throw 'Downloaded artifact ZIP SHA-256 mismatch.' }
            }
            $ArtifactPath = $downloadedZip
        } finally { $gh.Dispose(); $dl.Dispose() }
    }
    $commit = $Commit.ToLowerInvariant()
    function Read-ExpectedDigest([byte[]]$Bytes, [long]$ExeLength) {
        $f = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
        foreach ($line in ([Text.UTF8Encoding]::new($false, $true).GetString($Bytes).TrimStart([char]0xFEFF) -split '\r?\n')) {
            if (-not $line) { continue }
            if ($line -cnotmatch '\A([a-z][a-z0-9-]*)=([^\p{Cc}]*)\z' -or -not $f.TryAdd($Matches[1], $Matches[2])) { throw 'Invalid or duplicate provenance line.' }
        }
        $req = @{ recipe='lllcc666/ruffle@refs/heads/molehero'; 'recipe-commit'=$commit; upstream='https://github.com/ruffle-rs/ruffle.git'; 'upstream-tag'='v0.8.0'; 'upstream-commit'='cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'; target='x86_64-pc-windows-msvc'; executable=$exeName; 'executable-machine'='AMD64 PE (0x8664)' }
        foreach ($k in $req.Keys) { if (-not $f.ContainsKey($k) -or $f[$k] -cne $req[$k]) { throw "Provenance must declare $k=$($req[$k])." } }
        if (-not $f.ContainsKey('run') -or $f['run'] -cnotmatch '\A[1-9][0-9]*/[1-9][0-9]*\z') { throw 'Invalid provenance run field.' }
        if ($f.ContainsKey('executable-bytes') -and ($f['executable-bytes'] -cnotmatch '\A[1-9][0-9]{0,8}\z' -or [long]$f['executable-bytes'] -ne $ExeLength)) { throw 'Provenance executable-bytes mismatch.' }
        if (-not $f.ContainsKey('executable-sha256') -or $f['executable-sha256'] -cnotmatch '\A[0-9a-fA-F]{64}\z') { throw 'Invalid executable-sha256.' }
        $recipeText = [IO.File]::ReadAllText((Join-Path $project 'tools/build-ruffle-native.ps1'))
        $m = [regex]::Match($recipeText, '(?s)\$requiredPatches\s*=\s*@\((.*?)\)')
        if (-not $m.Success) { throw 'Cannot parse patch recipe.' }
        $patches = @([regex]::Matches($m.Groups[1].Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
        if ($patches.Count -ne 6 -or ($patches | Select-Object -Unique).Count -ne 6) { throw 'Expected six unique recipe patches.' }
        for ($i = 0; $i -lt $patches.Count; $i++) {
            $key = "patch-$($i + 1)"; $path = Join-Path $project $patches[$i]
            $expected = "$($patches[$i]) sha256=$(Get-Sha256 $path)"
            if (-not $f.ContainsKey($key) -or $f[$key] -cne $expected) { throw "Provenance patch mismatch: $key ($($patches[$i]))." }
        }
        Write-Host 'PATCHES_VERIFIED=6/6'
        return $f['executable-sha256'].ToLowerInvariant()
    }
    function Assert-Executable([string]$p, [long]$len, [string]$exp) {
        $fs = [IO.File]::OpenRead($p)
        try {
            $br = [IO.BinaryReader]::new($fs)
            if ($fs.Length -ne $len -or $len -lt 64 -or $br.ReadUInt16() -ne 0x5A4D) { throw 'Invalid MZ executable.' }
            $fs.Position = 0x3C; $pe = $br.ReadInt32(); if ($pe -lt 64 -or $pe -gt ($len - 26)) { throw 'Invalid PE offset.' }
            $fs.Position = $pe; if ($br.ReadUInt32() -ne 0x00004550 -or $br.ReadUInt16() -ne 0x8664) { throw 'Executable is not AMD64 PE.' }
            $sec = $br.ReadUInt16(); $fs.Position = [long]$pe + 20; $opt = $br.ReadUInt16(); $ch = $br.ReadUInt16(); $mag = $br.ReadUInt16()
            if ($sec -lt 1 -or $sec -gt 96 -or $opt -lt 112 -or ([long]$pe + 24 + $opt + 40 * $sec) -gt $len -or ($ch -band 0x2002) -ne 0x0002 -or $mag -ne 0x020B) { throw 'Expected a PE32+ executable image.' }
        } finally { $fs.Dispose() }
        if ((Get-Sha256 $p) -cne $exp) { throw 'Executable SHA-256 does not match provenance.' }
    }
    $source = [IO.Path]::GetFullPath($ArtifactPath, $PWD.ProviderPath); Assert-NoReparse $source; if (-not (Test-Path -LiteralPath $source)) { throw "Artifact not found: $source" }
    $kindRoot = [IO.Path]::Combine($project, 'runtime', 'native'); $dest = [IO.Path]::Combine($kindRoot, $commit)
    [void][IO.Directory]::CreateDirectory($kindRoot); Assert-NoReparse $kindRoot; Assert-NoReparse $dest
    $stage = [IO.Path]::Combine($kindRoot, '.install-' + [Guid]::NewGuid().ToString('N')); [void][IO.Directory]::CreateDirectory($stage); $zip = $null
    try {
        $stagedExe = [IO.Path]::Combine($stage, $exeName); $stagedMan = [IO.Path]::Combine($stage, $manifestName)
        if (Test-Path -LiteralPath $source -PathType Container) {
            $items = @(Get-ChildItem -LiteralPath $source -Force); if ($items.Count -ne 2) { throw 'Artifact directory must contain only the executable and provenance.' }
            foreach ($it in $items) { if (($it.Attributes -band ([IO.FileAttributes]::Directory -bor [IO.FileAttributes]::ReparsePoint)) -ne 0) { throw "Disallowed entry: $($it.Name)" } }
            $srcExe = [IO.Path]::Combine($source, $exeName); $srcMan = [IO.Path]::Combine($source, $manifestName)
            if (-not (Test-Path -LiteralPath $srcExe -PathType Leaf) -or -not (Test-Path -LiteralPath $srcMan -PathType Leaf)) { throw 'Missing executable or provenance.' }
            $exeLen = (Get-Item -LiteralPath $srcExe).Length; $manLen = (Get-Item -LiteralPath $srcMan).Length
            if ($exeLen -le 0 -or $exeLen -gt $maxExeBytes -or $manLen -le 0 -or $manLen -gt $maxManifestBytes) { throw 'Artifact file size out of bounds.' }
            [IO.File]::Copy($srcExe, $stagedExe, $false); [IO.File]::Copy($srcMan, $stagedMan, $false)
        } else {
            $zip = [IO.Compression.ZipFile]::OpenRead($source)
            $entries = @($zip.Entries | Where-Object { -not $_.FullName.EndsWith('/') })
            if ($entries.Count -ne 2) { throw 'Artifact archive must contain only the executable and provenance.' }
            $map = @{}
            foreach ($e in $entries) {
                if ($e.FullName -ne $e.Name -or $e.FullName.Contains('/') -or $e.FullName.Contains('\') -or $e.Name -notin @($exeName, $manifestName)) { throw "Disallowed zip entry: $($e.FullName)" }
                $map[$e.Name] = $e
            }
            $exeLen = $map[$exeName].Length; $manLen = $map[$manifestName].Length
            if ($exeLen -le 0 -or $exeLen -gt $maxExeBytes -or $manLen -le 0 -or $manLen -gt $maxManifestBytes) { throw 'Zip entry size out of bounds.' }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($map[$exeName], $stagedExe, $false)
            [IO.Compression.ZipFileExtensions]::ExtractToFile($map[$manifestName], $stagedMan, $false)
        }
        $expectedDigest = Read-ExpectedDigest ([IO.File]::ReadAllBytes($stagedMan)) $exeLen
        Assert-Executable $stagedExe $exeLen $expectedDigest
        $status = 'Installed'
        if (-not (Test-Path -LiteralPath $dest)) {
            try { [IO.Directory]::Move($stage, $dest); $stage = $null } catch [IO.IOException] { if (-not (Test-Path -LiteralPath $dest -PathType Container)) { throw } }
        }
        if ($null -ne $stage) {
            if ((Get-Sha256 $stagedExe) -cne (Get-Sha256 ([IO.Path]::Combine($dest, $exeName))) -or (Get-Sha256 $stagedMan) -cne (Get-Sha256 ([IO.Path]::Combine($dest, $manifestName)))) {
                throw "Refusing to overwrite an installation with different bytes: $dest"
            }
            $status = 'AlreadyInstalled'
        }
        if (-not $KeepOld) {
            foreach ($old in @(Get-ChildItem -LiteralPath $kindRoot -Directory -Force)) {
                if ($old.FullName -ieq $dest -or ($stage -and $old.FullName -ieq $stage)) { continue }
                Assert-NoReparse $old.FullName
                [IO.Directory]::Delete($old.FullName, $true)
                Write-Host "REMOVED_OLD_RUNTIME=$($old.FullName)"
            }
        }
        [pscustomobject]@{ Status=$status; Kind='native'; RecipeCommit=$commit; Executable=[IO.Path]::Combine($dest,$exeName); Provenance=[IO.Path]::Combine($dest,$manifestName); SHA256=$expectedDigest }
    } finally {
        if ($null -ne $zip) { $zip.Dispose() }
        if ($null -ne $stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction Continue }
    }
} finally {
    if ($downloadedZip -and (Test-Path -LiteralPath $downloadedZip)) { Remove-Item -LiteralPath $downloadedZip -Force -ErrorAction Continue }
}
