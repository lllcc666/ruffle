#Requires -Version 7.0
# MoleHero tooling: env layer. Dot-sourced by tools/mh.psm1; do not import directly.

#Requires -Version 7.0
Set-StrictMode -Version Latest
$script:Repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))

function Get-MhRuffleRepo {
    # Dual-repo layout: the Ruffle engine lives in a sibling repository so the
    # shared Cargo caches anchored at $script:Repo/build stay byte-identical.
    if ($env:MOLEHERO_RUFFLE_ROOT) { return [IO.Path]::GetFullPath($env:MOLEHERO_RUFFLE_ROOT) }
    return [IO.Path]::GetFullPath((Join-Path $script:Repo '../new-ruffle'))
}


function Get-MhSha256([Parameter(Mandatory)][string]$Path) {
    $stream = [IO.File]::OpenRead($Path); $hasher = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($hasher.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
    finally { $hasher.Dispose(); $stream.Dispose() }
}

function Get-MhProp($Obj, [string]$Name) {
    if ($null -eq $Obj) { return $null }
    $prop = $Obj.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

function Get-MhVsInstallPath {
    $vswhere = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Microsoft Visual Studio/Installer/vswhere.exe'
    if (![IO.File]::Exists($vswhere)) { throw 'vswhere.exe was not found.' }
    $vs = @(& $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
    if (!$? -or !$vs.Count) { throw 'Visual Studio 2022 C++ Build Tools not found.' }
    return $vs[0]
}

function Import-MhDevEnv {
    [CmdletBinding()]
    param([switch]$Refresh, [string]$CacheDirectory)
    if (!$IsWindows) { throw 'The development environment requires Windows.' }
    $vswhere = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Microsoft Visual Studio/Installer/vswhere.exe'
    $vs = @(Get-MhVsInstallPath)
    $vcvars = Join-Path $vs[0] 'VC/Auxiliary/Build/vcvars64.bat'
    if (![IO.File]::Exists($vcvars)) { throw "Missing vcvars64.bat: $vcvars" }
    $cacheDirectory = if ($CacheDirectory) { [IO.Path]::GetFullPath($CacheDirectory) } else { Join-Path $script:Repo 'build' }
    $cache = Join-Path $cacheDirectory '.env-cache.json'
    $rustup = 'D:\Rust\.cargo\bin\rustup.exe'
    $javaHome = $env:JAVA_HOME
    if (!$javaHome) {
        if ([IO.File]::Exists('D:/jdk-17.0.12+7/bin/java.exe')) { $javaHome = 'D:\jdk-17.0.12+7' }
        else {
            $javaCommands = @(Get-Command java.exe -CommandType Application -ErrorAction SilentlyContinue)
            if (!$javaCommands.Count) { throw 'JAVA_HOME is unset and java.exe was not found.' }
            $javaHome = Split-Path -Parent (Split-Path -Parent $javaCommands[0].Source)
        }
    }
    $java = [IO.Path]::GetFullPath((Join-Path $javaHome 'bin/java.exe'))
    $cached = $null
    if (!$Refresh -and [IO.File]::Exists($cache)) {
        try {
            $data = [IO.File]::ReadAllText($cache) | ConvertFrom-Json -AsHashtable
            $k = $data.key
            $valid = $k.version -eq 4 -and $k.vswhere -ceq $vswhere -and $k.vcvars -ieq $vcvars -and $k.rustup -ceq $rustup -and $k.java -ieq $java
            foreach ($name in 'vswhere','vcvars','java','rustup') {
                $path = [string]$k[$name]
                if (![IO.File]::Exists($path) -or [IO.File]::GetLastWriteTimeUtc($path).Ticks -ne [long]$k[($name + '_ticks')]) { $valid = $false; break }
            }
            if ($valid -and $data.vars -is [System.Collections.IDictionary] -and $data.path_prefix -is [string] -and $data.path_suffix -is [string]) {
                $cached = $data
            }
        } catch { $cached = $null }
    }
    if (!$cached) {

        foreach ($p in @($java, $rustup)) { if (![IO.File]::Exists($p)) { throw "Missing tool: $p" } }
        $key = [ordered]@{ version=4; vswhere=$vswhere; vcvars=$vcvars; java=$java; rustup=$rustup }
        foreach ($name in 'vswhere','vcvars','java','rustup') { $key[($name + '_ticks')] = [IO.File]::GetLastWriteTimeUtc($key[$name]).Ticks }
    }

    $state = 'hit'
    if (!$cached) {
        $state = 'rebuilt'
        [void][IO.Directory]::CreateDirectory($cacheDirectory)
        $commandFile = Join-Path $cacheDirectory '.mh-env-capture.cmd'
        $original = $env:Path
        $content = @('@echo off', 'chcp 65001 >nul', 'set "INCLUDE="', 'set "LIB="', 'set "LIBPATH="', 'set "VSCMD_VER="', 'set "__VSCMD_PREINIT_PATH="', ('call "{0}" >nul' -f $vcvars), 'if errorlevel 1 exit /b 1', 'set', '') -join ([string][char]13 + [char]10)
        $bytes = [Text.UTF8Encoding]::new($false).GetBytes($content)
        $stream = [IO.File]::Open($commandFile, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        try { $stream.Write($bytes, 0, $bytes.Length) } finally { $stream.Dispose() }
        try {
            $outputEncoding = [Console]::OutputEncoding
            try {
                [Console]::OutputEncoding = [Text.Encoding]::Unicode
                $lines = & $env:ComSpec /d /u /c ('"{0}"' -f $commandFile)
                if ($LASTEXITCODE -ne 0) { throw 'Failed to import Visual Studio environment.' }
            } finally { [Console]::OutputEncoding = $outputEncoding }
        } finally { [IO.File]::Delete($commandFile) }
        $vars = @{}; $prefix = $null; $suffix = $null
        foreach ($line in $lines) {
            $index = $line.IndexOf('=')
            if ($index -le 0) { continue }
            $name = $line.Substring(0, $index); $value = $line.Substring($index + 1)
            if ($name -ieq 'PATH') {
                $at = $value.IndexOf($original, [StringComparison]::OrdinalIgnoreCase)
                if ($at -lt 0) { throw 'Cannot safely extract Visual Studio PATH additions.' }
                $prefix = $value.Substring(0, $at); $suffix = $value.Substring($at + $original.Length)
            } elseif ($name -match '^(?i:INCLUDE|LIB|LIBPATH|VCINSTALLDIR|VCIDEInstallDir|VCToolsInstallDir|VCToolsRedistDir|VCToolsVersion|VSINSTALLDIR|VS170COMNTOOLS|VSCMD_ARG_.*|VSCMD_VER|WindowsSdk.*|UCRT.*|UniversalCRTSdkDir|Framework.*|ExtensionSdkDir|DevEnvDir)$') {
                $vars[$name] = $value
            }
        }
        if ($null -eq $prefix) { throw 'Visual Studio PATH was not captured.' }
        $cached = @{ key=$key; vars=$vars; path_prefix=$prefix; path_suffix=$suffix }
        [IO.File]::WriteAllText($cache, (ConvertTo-Json -InputObject $cached -Depth 6), [Text.UTF8Encoding]::new($false))
    }
    foreach ($entry in $cached.vars.GetEnumerator()) {
        $value = [string]$entry.Value
        if ($entry.Key -in @('INCLUDE','LIB','LIBPATH')) {
            $inherited = [Environment]::GetEnvironmentVariable($entry.Key, 'Process')
            if ($inherited -and $value -and $inherited.StartsWith($value, [StringComparison]::OrdinalIgnoreCase)) { $value = $inherited }
            elseif ($inherited) { $value = @($value, $inherited).Where({ $_ }) -join ';' }
        }
        [Environment]::SetEnvironmentVariable($entry.Key, $value, 'Process')
    }
    $env:JAVA_HOME = $javaHome
    $env:RUSTUP_HOME = Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6/rustup'
    $env:CARGO_HOME = Join-Path $script:Repo 'build/ruffle-cargo-home'
    $env:CARGO_TARGET_DIR = Join-Path $script:Repo 'build/ruffle-final-fresh-check'
    $prefix = "D:\Rust\.cargo\bin;$javaHome\bin;$($cached.path_prefix)"
    if (!$env:Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        $env:Path = (@(($prefix + $env:Path + $cached.path_suffix) -split ';') | Where-Object { !$_ -or $seen.Add($_) }) -join ';'
    }
    [pscustomobject]@{ Cache=$state; Vcvars=$vcvars; Java=$java; Rustup=$rustup; CachePath=$cache }
}

function Get-MhBuildFingerprint {
    param([switch]$Profile, [string[]]$CargoFeatures = @())
    $files = foreach ($name in 'cl.exe','link.exe','lib.exe','rc.exe','java.exe','rustup.exe','rustc.exe','cargo.exe') {
        $command = Get-Command $name -CommandType Application -ErrorAction Stop | Select-Object -First 1
        $file = Get-Item -LiteralPath $command.Source
        [pscustomobject]@{ name=$name; path=$file.FullName; bytes=$file.Length; modified=$file.LastWriteTimeUtc.Ticks }
    }
    $variables = @(Get-ChildItem Env: | Where-Object { $_.Name -match '^(?i:RUST.*|CARGO_.*|CC.*|CXX.*|CL|_CL_|LINK|_LINK_|INCLUDE|LIB|LIBPATH|JAVA_HOME|WindowsSdk.*|VCTools.*|VCINSTALLDIR|SOURCE_DATE_EPOCH)$' } | Sort-Object Name | ForEach-Object { [pscustomobject]@{ name=$_.Name; value=$_.Value } })
    $json = ConvertTo-Json -InputObject ([ordered]@{ version=2; files=@($files); variables=$variables; profile=[bool]$Profile; cargo_features=@($CargoFeatures) }) -Depth 6 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($json); $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant() } finally { $sha.Dispose() }
}

function Test-MhRuntimeReuse([string]$RuntimeDir, [string]$Commit, [bool]$Dirty, [string]$Rustc, [string]$BuildFingerprint) {
    if ($Dirty -or !$Commit -or !$Rustc) { return $false }
    $exe = Join-Path $RuntimeDir 'ruffle.exe'; $file = Join-Path $RuntimeDir 'provenance.json'
    if (!(Test-Path -LiteralPath $exe -PathType Leaf) -or !(Test-Path -LiteralPath $file -PathType Leaf)) { return $false }
    try {
        $p = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json -AsHashtable
        return ($p.source_mode -ceq 'direct-local' -and $p.source_dirty -is [bool] -and $p.source_dirty -ceq $false -and $p.recipe_commit -ceq $Commit -and $p.rustc_version -ceq $Rustc -and $BuildFingerprint -cmatch '^[0-9a-f]{64}$' -and $p.build_fingerprint -ceq $BuildFingerprint -and $p.runtime_sha256 -ceq (Get-MhSha256 $exe))
    } catch { return $false }
}

function Get-MhDoctor {
    $root = $script:Repo
    $state = @(& git.exe -C $root status --porcelain --untracked-files=normal)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect git status.' }
    $paths = @('build/.env-cache.json','build/ruffle-cargo-home','build/ruffle-final-fresh-check','build/desktop-de2bf33f','runtime/native','artifacts/MoleHeroDesktop.exe')
    $ruffleRepo = Get-MhRuffleRepo
    $ruffleExists = [bool](Test-Path -LiteralPath $ruffleRepo -PathType Container)
    $ruffleCargoToml = [bool](Test-Path -LiteralPath (Join-Path $ruffleRepo 'Cargo.toml') -PathType Leaf)
    $ruffleState = $null; $ruffleBranch = $null; $ruffleHead = $null
    if ($ruffleExists -and $ruffleCargoToml) {
        $rs = @(& git.exe -C $ruffleRepo status --porcelain --untracked-files=normal 2>$null); $rsExit = $LASTEXITCODE
        if ($rsExit -eq 0) {
            $ruffleState = $rs
            $rb = @(& git.exe -C $ruffleRepo branch --show-current 2>$null); if ($rb.Count -and $rb[0]) { $ruffleBranch = [string]$rb[0] }
            $rh = @(& git.exe -C $ruffleRepo rev-parse --short=8 HEAD 2>$null); if ($LASTEXITCODE -eq 0 -and $rh.Count -and $rh[0]) { $ruffleHead = ([string]$rh[0]).Trim() }
        }
    }
    [pscustomobject]@{ Root=$root; PowerShell=$PSVersionTable.PSVersion.ToString(); GitDirty=$state; FixedPaths=@($paths | ForEach-Object { [pscustomobject]@{ Path=$_; Exists=(Test-Path -LiteralPath (Join-Path $root $_)) } }); FreeBytes=(Get-PSDrive -Name ([IO.Path]::GetPathRoot($root).Substring(0,1))).Free; RuffleRepo=$ruffleRepo; RuffleRepoExists=$ruffleExists; RuffleCargoToml=$ruffleCargoToml; RuffleGitDirty=$ruffleState; RuffleBranch=$ruffleBranch; RuffleHead=$ruffleHead }
}
