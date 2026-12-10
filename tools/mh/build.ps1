#Requires -Version 7.0
# MoleHero tooling: build layer. Dot-sourced by tools/mh.psm1; do not import directly.

function Invoke-MhLocalBuild {
[CmdletBinding()]
param([switch]$KeepOld, [switch]$Force, [switch]$RefreshEnv, [switch]$CheckReuse, [switch]$Profile)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$watch = [Diagnostics.Stopwatch]::StartNew()
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$ruffleRepo = Get-MhRuffleRepo
if (!(Test-Path -LiteralPath $ruffleRepo -PathType Container)) { throw "Ruffle engine repo not found: $ruffleRepo (set MOLEHERO_RUFFLE_ROOT or create ../new-ruffle)." }
if (!(Test-Path -LiteralPath (Join-Path $ruffleRepo 'Cargo.toml') -PathType Leaf)) { throw "Ruffle engine Cargo.toml not found: $ruffleRepo" }
Import-MhDevEnv -Refresh:$RefreshEnv | Out-Null
$commitRows = @(& git.exe -C $ruffleRepo rev-parse --verify HEAD 2>$null); $commitExit = $LASTEXITCODE
$commit = if ($commitExit -eq 0 -and $commitRows.Count) { ([string]$commitRows[0]).Trim() } else { '' }
if ($commit -notmatch '^[0-9a-f]{40}$') { throw "Cannot identify Ruffle recipe commit in $ruffleRepo (git init + commit the engine repo first)." }
$shortRows = @(& git.exe -C $ruffleRepo rev-parse --short=8 HEAD 2>$null); $shortExit = $LASTEXITCODE
$short = if ($shortExit -eq 0 -and $shortRows.Count) { ([string]$shortRows[0]).Trim() } else { '' }
if ($short -notmatch '^[0-9a-f]+$') { throw 'Cannot identify short Ruffle recipe commit.' }
$dirtyRows = @(& git.exe -C $ruffleRepo status --porcelain --untracked-files=normal 2>$null); $dirtyExit = $LASTEXITCODE
if ($dirtyExit -ne 0) { throw 'Cannot inspect Ruffle source status.' }
$dirty = [bool]$dirtyRows.Count
$moleheroRows = @(& git.exe -C $repo rev-parse --verify HEAD 2>$null); $moleheroExit = $LASTEXITCODE
$moleheroCommit = if ($moleheroExit -eq 0 -and $moleheroRows.Count -and ([string]$moleheroRows[0]).Trim() -match '^[0-9a-f]{40}$') { ([string]$moleheroRows[0]).Trim() } else { $null }
$moleheroDirtyRows = @(& git.exe -C $repo status --porcelain --untracked-files=normal 2>$null)
$moleheroDirty = [bool]($LASTEXITCODE -eq 0 -and $moleheroDirtyRows.Count)
$rustc = (& rustc.exe --version | Select-Object -First 1)
if ($LASTEXITCODE -ne 0 -or -not $rustc) { throw 'Cannot identify rustc version.' }
$cargoFeatures = @()
if ($Profile) { $cargoFeatures += 'tracy_avm' }
$buildFingerprint = Get-MhBuildFingerprint -Profile:$Profile -CargoFeatures $cargoFeatures
$runtimeRoot = Join-Path $repo 'runtime/native'
$runtimeDir = Join-Path $runtimeRoot "local-$short"
$reused = !$Force -and (Test-MhRuntimeReuse -RuntimeDir $runtimeDir -Commit $commit -Dirty $dirty -Rustc $rustc -BuildFingerprint $buildFingerprint)
if ($CheckReuse) { [pscustomobject]@{ Reusable=$reused; Dirty=$dirty; RuntimeDir=$runtimeDir; RecipeCommit=$commit; RuffleRepo=$ruffleRepo; MoleHeroCommit=$moleheroCommit; MoleHeroDirty=$moleheroDirty }; return }
if ($reused) {
    $status = @(& git.exe -C $ruffleRepo status --porcelain --untracked-files=normal)
    if ($LASTEXITCODE -ne 0 -or $status.Count) { $reused = $false }
}
if ($reused) {
    $runtime = Join-Path $runtimeDir 'ruffle.exe'; $sha = Get-MhSha256 $runtime; $bytes = (Get-Item -LiteralPath $runtime).Length
    if (!$KeepOld) { foreach ($old in Get-ChildItem -LiteralPath $runtimeRoot -Directory -Force) {
        if ($old.FullName -ine $runtimeDir) {
            if ($old.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing to remove runtime link: $($old.FullName)" }
            Remove-Item -LiteralPath $old.FullName -Recurse -Force
        }
    } }
    $watch.Stop(); Write-Host 'RUNTIME_REUSED=1'; Write-Host "RUNTIME_PATH=$runtime"; Write-Host "RUNTIME_BYTES=$bytes"; Write-Host "RUNTIME_SHA256=$sha"; Write-Host "ELAPSED_SECONDS=$([Math]::Round($watch.Elapsed.TotalSeconds, 2))"
    [pscustomobject]@{ RuntimeDir=$runtimeDir; RecipeCommit=$commit; RuntimeSha256=$sha; RuntimeBytes=$bytes }; return
}
Push-Location -LiteralPath $ruffleRepo
try {
    $cargoArgs = @('build', '--locked', '--release', '--manifest-path', (Join-Path $ruffleRepo 'Cargo.toml'), '--package', 'ruffle_desktop', '--bin', 'ruffle_desktop', '--target', 'x86_64-pc-windows-msvc')
    if ($cargoFeatures.Count) { $cargoArgs += '--features', ($cargoFeatures -join ',') }
    & cargo.exe @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed: $LASTEXITCODE" }
} finally { Pop-Location }
$built = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/ruffle_desktop.exe'
if (-not (Test-Path -LiteralPath $built -PathType Leaf)) { throw "Missing runtime: $built" }
$runtimeRoot = Join-Path $repo 'runtime/native'
$runtimeDir = Join-Path $runtimeRoot "local-$short"
[void][IO.Directory]::CreateDirectory($runtimeDir)
$runtime = Join-Path $runtimeDir 'ruffle.exe'
[IO.File]::Copy($built, $runtime, $true)
$sha = Get-MhSha256 $runtime
$bytes = (Get-Item -LiteralPath $runtime).Length
$cargoLockSha = if (Test-Path -LiteralPath (Join-Path $ruffleRepo 'Cargo.lock') -PathType Leaf) { (Get-FileHash -LiteralPath (Join-Path $ruffleRepo 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant() } else { $null }
$provenance = [ordered]@{
    source_mode = 'direct-local'; recipe_commit = $commit; source_dirty = $dirty
    profile = [bool]$Profile; cargo_features = @($cargoFeatures)
    rustc_version = $rustc; build_fingerprint = $buildFingerprint; runtime_sha256 = $sha; built_at_utc = [DateTime]::UtcNow.ToString('o')
    ruffle_commit = $commit; ruffle_dirty = $dirty; molehero_commit = $moleheroCommit; molehero_dirty = $moleheroDirty; ruffle_root = $ruffleRepo; cargo_lock_sha256 = $cargoLockSha
}
$provenance | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $runtimeDir 'provenance.json') -Encoding utf8NoBOM
if (-not $KeepOld) {
    foreach ($old in Get-ChildItem -LiteralPath $runtimeRoot -Directory -Force) {
        if ($old.FullName -ine $runtimeDir) {
            if ($old.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing to remove runtime link: $($old.FullName)" }
            Remove-Item -LiteralPath $old.FullName -Recurse -Force
        }
    }
}
$watch.Stop()
Write-Host "RUNTIME_PATH=$runtime"
Write-Host "RUNTIME_BYTES=$bytes"
Write-Host "RUNTIME_SHA256=$sha"
Write-Host "ELAPSED_SECONDS=$([Math]::Round($watch.Elapsed.TotalSeconds, 2))"
[pscustomobject]@{ RuntimeDir=$runtimeDir; RecipeCommit=$commit; RuntimeSha256=$sha; RuntimeBytes=$bytes; RuffleRepo=$ruffleRepo; RuffleDirty=$dirty; MoleHeroCommit=$moleheroCommit; MoleHeroDirty=$moleheroDirty }
}

function Invoke-MhNativeBuild {
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or
    $env:GITHUB_REPOSITORY -notin @('lllcc666/ruffle', 'lllcc666/new-ruffle') -or $env:GITHUB_REF -cne 'refs/heads/molehero' -or
    $env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$') {
    throw 'Build requires the authorized GitHub-hosted Windows x64 workflow.'
}
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
if ((& git.exe -C $repo rev-parse --verify HEAD).Trim() -cne $env:GITHUB_SHA -or $LASTEXITCODE -ne 0) { throw 'Source checkout does not match the workflow commit.' }
if (@(& git.exe -C $repo status --porcelain --untracked-files=normal).Count -ne 0 -or $LASTEXITCODE -ne 0) { throw 'Source checkout is not clean.' }
$env:SOURCE_DATE_EPOCH = (& git.exe -C $repo show -s --format=%ct HEAD).Trim()
if ($LASTEXITCODE -ne 0) { throw 'Cannot read commit time.' }
$target = 'x86_64-pc-windows-msvc'
$toolchain = "1.99.0-$target"
$vs = Get-MhVsInstallPath
& (Join-Path $vs 'Common7/Tools/Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
if (-not ((& rustup.exe toolchain list) -match [regex]::Escape($toolchain))) {
    & rustup.exe toolchain install $toolchain --profile minimal
    if ($LASTEXITCODE -ne 0) { throw 'Rust toolchain installation failed.' }
}
$targetDir = if ($env:MOLEHERO_CARGO_TARGET_DIR) { $env:MOLEHERO_CARGO_TARGET_DIR } else { Join-Path $env:RUNNER_TEMP 'molehero-cargo-target' }
$env:CARGO_TARGET_DIR = $targetDir
$rustc = (& rustup.exe run $toolchain rustc --version | Select-Object -First 1)
if ($LASTEXITCODE -ne 0) { throw 'Cannot read rustc version.' }
Push-Location -LiteralPath $repo
try {
    & rustup.exe run $toolchain cargo build --locked --release --package ruffle_desktop --bin ruffle_desktop --target $target
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed: $LASTEXITCODE" }
} finally { Pop-Location }
$exe = Join-Path $targetDir "$target/release/ruffle_desktop.exe"
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing runtime: $exe" }
$stage = Join-Path $env:RUNNER_TEMP 'molehero-ruffle-native-artifact'
if (Test-Path -LiteralPath $stage) { throw "Artifact staging directory already exists: $stage" }
[void][IO.Directory]::CreateDirectory($stage)
$name = 'ruffle-molehero-native-v0.8.0-win64.exe'
[IO.File]::Copy($exe, (Join-Path $stage $name), $false)
$sha = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
$provenance = [ordered]@{
    source_mode = 'direct-ci'
    recipe_commit = $env:GITHUB_SHA
    recipe_repository = $env:GITHUB_REPOSITORY
    run_id = $env:GITHUB_RUN_ID
    run_attempt = $env:GITHUB_RUN_ATTEMPT
    rustc_version = $rustc
    target = $target
    cargo_lock_sha256 = (Get-FileHash -LiteralPath (Join-Path $repo 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()
    runtime_sha256 = $sha
    built_at_utc = [DateTime]::UtcNow.ToString('o')
}
$json = $provenance | ConvertTo-Json
$json | Set-Content -LiteralPath (Join-Path $stage 'provenance.json') -Encoding utf8NoBOM
@('### MoleHero native Ruffle (compile only)', '', '```json', $json, '```') | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8NoBOM
Write-Host "RUNTIME_SHA256=$sha"
}

function Test-MhCmakeReuse([string]$BuildDir, [string]$RuntimeDir, [string]$Runtime, [string]$Sha, [string]$Sdk, [string]$Source) {
    $cache = Join-Path $BuildDir 'CMakeCache.txt'
    if (!(Test-Path -LiteralPath $cache -PathType Leaf) -or !(Test-Path -LiteralPath (Join-Path $BuildDir 'MoleHeroDesktop.vcxproj') -PathType Leaf)) { return $false }
    $actual = @{}
    foreach ($line in [IO.File]::ReadLines($cache)) { if ($line -match '^([^#/:]+):[^=]+=(.*)$') { $actual[$Matches[1]] = $Matches[2] } }
    $expected = @{ MOLEHERO_RUFFLE_EXE=$Runtime; MOLEHERO_RUFFLE_SHA=$Sha; MOLEHERO_WEBVIEW2_SDK=$Sdk; CMAKE_HOME_DIRECTORY=$Source; CMAKE_GENERATOR='Visual Studio 17 2022'; CMAKE_GENERATOR_PLATFORM='x64' }
    foreach ($name in $expected.Keys) { if (!$actual.ContainsKey($name) -or $actual[$name] -ine $expected[$name]) { return $false } }
    if ($actual['CMAKE_SUPPRESS_REGENERATION'] -match '^(?i:ON|YES|TRUE|Y|1)$') { return $false }
    # Embedded-resource freshness: the generated .rc records configure-time
    # SHA-256 for every embedded input. Any drift on disk (ui html, license)
    # or a CMakeLists.txt newer than the cache invalidates reuse, so the
    # next deliver reconfigures instead of silently shipping stale resources.
    try {
        $rcPath = Join-Path $BuildDir 'client_embedded.rc'
        if (!(Test-Path -LiteralPath $rcPath -PathType Leaf)) { return $false }
        $firstLine = [IO.File]::ReadLines($rcPath) | Select-Object -First 1
        if ($firstLine -notmatch '^// sha256: ([0-9a-f]{64}) ([0-9a-f]{64}) ([0-9a-f]{64}) ([0-9a-f]{64}) ([0-9a-f]{64}) ([0-9a-f]{64})') { return $false }
        $recordedLicense = $Matches[2]; $recordedUi = $Matches[3]; $recordedIco = $Matches[6]
        $licenseNow = Get-MhSha256 (Join-Path $Source 'RUFFLE-LICENSE.md')
        $uiNow = Get-MhSha256 (Join-Path $Source 'ui/index.html')
        $icoNow = Get-MhSha256 (Join-Path $Source 'assets/molehero.ico')
        if ($licenseNow -cne $recordedLicense -or $uiNow -cne $recordedUi -or $icoNow -cne $recordedIco) { return $false }
        $cmakeLists = Join-Path $Source 'CMakeLists.txt'
        if ((Get-Item -LiteralPath $cmakeLists).LastWriteTimeUtc -gt (Get-Item -LiteralPath $cache).LastWriteTimeUtc) { return $false }
    } catch { return $false }
    try {
        $manifest = Join-Path $RuntimeDir 'provenance.json'
        if (Test-Path -LiteralPath $manifest -PathType Leaf) {
            $record = [IO.File]::ReadAllText($manifest) | ConvertFrom-Json -AsHashtable
            return ($record.source_mode -cin @('direct-local','direct-ci') -and $record.recipe_commit -cmatch '^[0-9a-f]{40}$' -and $record.runtime_sha256 -ieq $Sha)
        }
        $manifest = Join-Path $RuntimeDir 'native-build-provenance.txt'
        return ((Test-Path -LiteralPath $manifest -PathType Leaf) -and [IO.File]::ReadAllText($manifest).Contains("executable-sha256=$Sha"))
    } catch { return $false }
}

function Install-MhActionsBuild {
[CmdletBinding(PositionalBinding = $false)]
param(
    [ValidateSet('Native')][string]$Kind = 'Native',
    [ValidatePattern('\A([0-9a-fA-F]{40}|)\z')][string]$Commit = '',
    [string]$ArtifactPath = '',
    [string]$RunId = '',
    [string]$Repo = 'lllcc666/new-ruffle',
    [string]$ArtifactName = 'molehero-ruffle-native-v0.8.0-win64-compile-only',
    [ValidateRange(1, 32)][int]$Chunks = 12,
    [switch]$KeepOld
)
$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; Set-StrictMode -Version Latest
if (-not $IsWindows -or $PWD.Provider.Name -ne 'FileSystem') { throw 'Use PowerShell 7 on Windows from a file-system location.' }
if (-not $RunId -and (-not $Commit -or -not $ArtifactPath)) { throw 'Specify either -RunId <id> (parallel download) or -Commit <40-hex> -ArtifactPath <path>.' }
Add-Type -AssemblyName System.IO.Compression.FileSystem, System.Net.Http
$exeName = 'ruffle-molehero-native-v0.8.0-win64.exe'; $manifestName = 'provenance.json'; $maxExeBytes = 256MB; $maxManifestBytes = 64KB
function Assert-NoReparse([string]$p) { if ((Test-Path -LiteralPath $p) -and ([IO.File]::GetAttributes($p) -band ([IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Device)) -ne 0) { throw "Reparse points/devices disallowed: $p" } }

$project = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..')); Assert-NoReparse $project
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
            $downloadPath = Join-Path $project 'build/.molehero-actions-download.zip'
            if (Test-Path -LiteralPath $downloadPath) { throw "Download staging file already exists: $downloadPath" }
            $downloadedZip = $downloadPath
            [void][IO.Directory]::CreateDirectory((Split-Path -Parent $downloadedZip))
            $out = [IO.File]::Create($downloadedZip)
            try {
                foreach ($r in $resps) {
                    try { [void]$r.EnsureSuccessStatusCode(); $bytes = $r.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult(); $out.Write($bytes, 0, $bytes.Length) } finally { $r.Dispose() }
                }
            } finally { $out.Dispose() }
            if ($art.PSObject.Properties['digest'] -and $art.digest -match '^sha256:([0-9a-fA-F]{64})$') {
                if ((Get-MhSha256 $downloadedZip) -cne $Matches[1].ToLowerInvariant()) { throw 'Downloaded artifact ZIP SHA-256 mismatch.' }
            }
            $ArtifactPath = $downloadedZip
        } finally { $gh.Dispose(); $dl.Dispose() }
    }
    $commit = $Commit.ToLowerInvariant()
    function Read-ExpectedDigest([byte[]]$Bytes, [long]$ExeLength) {
        try { $f = [Text.UTF8Encoding]::new($false, $true).GetString($Bytes).TrimStart([char]0xFEFF) | ConvertFrom-Json -AsHashtable }
        catch { throw 'Invalid direct-source provenance JSON.' }
        if ($f['source_mode'] -cne 'direct-ci' -or $f['recipe_commit'] -cne $commit -or
            $f['recipe_repository'] -cne $Repo -or $f['target'] -cne 'x86_64-pc-windows-msvc') {
            throw 'Direct-source provenance does not match the requested repository, commit, or target.'
        }
        if ([string]$f['run_id'] -notmatch '^[1-9][0-9]*$' -or [string]$f['run_attempt'] -notmatch '^[1-9][0-9]*$') { throw 'Invalid provenance run.' }
        if ($RunId -and [string]$f['run_id'] -cne $RunId) { throw 'Provenance run does not match requested run.' }
        if ([string]$f['runtime_sha256'] -notmatch '^[0-9a-f]{64}$') { throw 'Invalid runtime SHA-256.' }
        Write-Host 'DIRECT_SOURCE_PROVENANCE_VERIFIED=1'
        return [string]$f['runtime_sha256']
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
        if ((Get-MhSha256 $p) -cne $exp) { throw 'Executable SHA-256 does not match provenance.' }
    }
    $source = [IO.Path]::GetFullPath($ArtifactPath, $PWD.ProviderPath); Assert-NoReparse $source; if (-not (Test-Path -LiteralPath $source)) { throw "Artifact not found: $source" }
    $kindRoot = [IO.Path]::Combine($project, 'runtime', 'native'); $dest = [IO.Path]::Combine($kindRoot, $commit)
    [void][IO.Directory]::CreateDirectory($kindRoot); Assert-NoReparse $kindRoot; Assert-NoReparse $dest
    $stagePath = [IO.Path]::Combine($kindRoot, '.install')
    if (Test-Path -LiteralPath $stagePath) { throw "Runtime staging directory already exists: $stagePath" }
    [void][IO.Directory]::CreateDirectory($stagePath); $stage = $stagePath; $zip = $null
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
            if ((Get-MhSha256 $stagedExe) -cne (Get-MhSha256 ([IO.Path]::Combine($dest, $exeName))) -or (Get-MhSha256 $stagedMan) -cne (Get-MhSha256 ([IO.Path]::Combine($dest, $manifestName)))) {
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
}
