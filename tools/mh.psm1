#Requires -Version 7.0
Set-StrictMode -Version Latest
$script:Repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
function Get-MhSha256([Parameter(Mandatory)][string]$Path) {
    $stream = [IO.File]::OpenRead($Path); $hasher = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($hasher.ComputeHash($stream)).Replace('-', '').ToLowerInvariant() }
    finally { $hasher.Dispose(); $stream.Dispose() }
}
function Import-MhDevEnv {
    [CmdletBinding()]
    param([switch]$Refresh, [string]$CacheDirectory)
    if (!$IsWindows) { throw 'The development environment requires Windows.' }
    $vswhere = Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Microsoft Visual Studio/Installer/vswhere.exe'
    if (![IO.File]::Exists($vswhere)) { throw 'vswhere.exe was not found.' }
    $vs = @(& $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
    if (!$? -or !$vs.Count) { throw 'Visual Studio 2022 C++ Build Tools not found.' }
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

function Get-MhLogs {
[CmdletBinding()]
param([ValidateRange(1, 2147483647)][int]$Session = 1, [switch]$AllSessions, [switch]$Json)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Join-Path $env:LOCALAPPDATA 'MoleHeroRuffle/Desktop/cache/log'
$hostPath = Join-Path $root 'host.log'
$logPath = Join-Path $root 'ruffle.log'
$panicPath = Join-Path $root 'runtime-panic.log'
function Hide-Secrets([string]$s) {
    [regex]::Replace($s, '(?i)\b(mm\s*=\s*)[^&#\s"''<>]*', '$1[REDACTED]')
}
function Local-Time([string]$s) {
    $d = [DateTime]::ParseExact($s, 'yyyy-MM-dd HH:mm:ss', [Globalization.CultureInfo]::InvariantCulture)
    [DateTimeOffset]::new($d, [TimeSpan]::FromHours(8))
}
function New-Session($time, $hash, $hostName) {
    [pscustomobject]@{
        start=$time; end=$null; end_inferred=$false; runtime_sha256=$hash; host=$hostName
        exit_code=$null; memory=[Collections.Generic.List[object]]::new()
        slow=[Collections.Generic.List[object]]::new(); errors=@{}; panic_count=0; ambiguous_lines=0
    }
}
if (!(Test-Path -LiteralPath $hostPath -PathType Leaf)) { throw 'host.log not found.' }
if (!(Test-Path -LiteralPath $logPath -PathType Leaf)) { throw 'ruffle.log not found.' }
$sessions = [Collections.Generic.List[object]]::new()
$reader = [IO.StreamReader]::new($hostPath, [Text.Encoding]::Unicode, $true)
try {
    while ($null -ne ($line = $reader.ReadLine())) {
        if ($line -notmatch '^\[(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)\] runtime-sha256=([0-9a-fA-F]{64}) host=(.*?)(?: exit-code-dec=(\d+) exit-code=(0x[0-9a-fA-F]+))?$') { continue }
        $time = Local-Time $Matches[1]; $hash = $Matches[2].ToLowerInvariant()
        $hostName = Hide-Secrets $Matches[3]
        $code = if ($Matches.ContainsKey(4)) { $Matches[4] } else { $null }
        if ($null -eq $code) {
            $sessions.Add((New-Session $time $hash $hostName))
        } else {
            for ($i = $sessions.Count - 1; $i -ge 0; $i--) {
                $candidate = $sessions[$i]
                if ($null -eq $candidate.end -and $candidate.runtime_sha256 -eq $hash -and $candidate.host -eq $hostName -and $candidate.start -le $time) {
                    $candidate.end = $time; $candidate.exit_code = [long]$code; break
                }
            }
        }
    }
} finally { $reader.Dispose() }
if ($sessions.Count -eq 0) { throw 'No session start records found in host.log.' }
for ($i = 0; $i -lt $sessions.Count - 1; $i++) {
    if ($null -eq $sessions[$i].end) {
        $sessions[$i].end = $sessions[$i + 1].start
        $sessions[$i].end_inferred = $true
    }
}
if (!$AllSessions -and $Session -gt $sessions.Count) { throw "Session exceeds available sessions: $($sessions.Count)." }
$selected = if ($AllSessions) { @($sessions) } else { @($sessions[$sessions.Count - $Session]) }
$reader = [IO.StreamReader]::new($logPath, [Text.Encoding]::UTF8, $true)
try {
    while ($null -ne ($line = $reader.ReadLine())) {
        $isMemory = $line.Contains('Memory stats:')
        $isSlow = $line.Contains('Slow frame:')
        $isError = $line.Contains(' ERROR ')
        if (!$isMemory -and !$isSlow -and !$isError) { continue }
        if ($line -notmatch '^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:\d\d))\s') { continue }
        $time = [DateTimeOffset]::Parse($Matches[1], [Globalization.CultureInfo]::InvariantCulture)
        $owners = [Collections.Generic.List[object]]::new()
        $overlap = 0
        foreach ($s in $sessions) {
            if ($time -ge $s.start -and ($null -eq $s.end -or $time -le $s.end)) {
                $overlap++
                if ($AllSessions -or [object]::ReferenceEquals($s, $selected[0])) { $owners.Add($s) }
            }
        }
        if (!$owners.Count) { continue }
        $safeLine = Hide-Secrets $line
        $timeText = $time.ToOffset([TimeSpan]::FromHours(8)).ToString('o')
        foreach ($s in $owners) {
            if ($overlap -gt 1) { $s.ambiguous_lines++ }
            if ($isMemory) {
                $fields = @{}
                foreach ($m in [regex]::Matches($safeLine, '\b([a-z_]+)=([^\s]+)')) { $fields[$m.Groups[1].Value] = $m.Groups[2].Value }
                $s.memory.Add([pscustomobject]@{ time=$timeText; fields=$fields; line=$safeLine })
            }
            if ($isSlow) {
                $slowMatch = [regex]::Match($safeLine, 'Slow frame:\s+total=(?<total>\d+(?:\.\d+)?)ms\s+update=(?<update>\d+(?:\.\d+)?)ms\s+render=(?<render>\d+(?:\.\d+)?)ms(?:\s+frames=(?<frames>\d+))?(?<breakdown>(?:\s+.*)?)$')
                if ($slowMatch.Success) {
                    $frames = if ($slowMatch.Groups['frames'].Success) { [long]$slowMatch.Groups['frames'].Value } else { $null }
                    $breakdown = $slowMatch.Groups['breakdown'].Value.Trim()
                    if (!$breakdown) { $breakdown = $null }
                    $s.slow.Add([pscustomobject]@{ time=$timeText; total=[double]::Parse($slowMatch.Groups['total'].Value, [Globalization.CultureInfo]::InvariantCulture); update=[double]::Parse($slowMatch.Groups['update'].Value, [Globalization.CultureInfo]::InvariantCulture); render=[double]::Parse($slowMatch.Groups['render'].Value, [Globalization.CultureInfo]::InvariantCulture); frames=$frames; breakdown=$breakdown; line=$safeLine })
                }
            }
            if ($isError) {
                $template = $safeLine -replace '^\S+\s+ERROR\s+', '' -replace '(?i)https?://[^\s"''<>]+', '[URL]' -replace '\b\d+\b', '#'
                if (!$s.errors.ContainsKey($template)) { $s.errors[$template] = 0 }
                $s.errors[$template]++
            }
        }
    }
} finally { $reader.Dispose() }
# Legacy records have no escaping or unambiguous delimiter. Refuse attribution
# when a nested header or multiple timestamps make a record ambiguous.
$panicSummary = [pscustomobject]@{ unknown=0 }
function Add-Panic([string]$epoch) {
    $seconds = 0L
    if (!$epoch -or ![long]::TryParse($epoch, [ref]$seconds)) { $panicSummary.unknown++; return }
    try { $time = [DateTimeOffset]::FromUnixTimeSeconds($seconds) }
    catch { $panicSummary.unknown++; return }
    foreach ($s in $selected) { if ($time -ge $s.start -and ($null -eq $s.end -or $time -le $s.end)) { $s.panic_count++ } }
}
function Finish-LegacyPanic($record) {
    if ($record.ambiguous -or $record.timestamps -ne 1) { Add-Panic $null }
    else { Add-Panic $record.epoch }
}
if (Test-Path -LiteralPath $panicPath -PathType Leaf) {
    $legacyHeader = '^Game process \d+ panicked at (?:None|Some\(Location \{ file: "(?:[^"\\]|\\.)*", line: \d+, column: \d+ \}\))$|^thread(?: ''[^''\r\n]*'')? panicked at .+$'
    $singleLine = '^\[molehero-panic\] pid=(?<pid>\d+) utc_epoch_seconds=(?<epoch>\d+) utc=(?<utc>\S+) local=(?<local>\S+) location=(?<location>.*?) message=(?<message>"(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*")$'
    $pending = $null
    foreach ($line in [IO.File]::ReadLines($panicPath)) {
        $single = [regex]::Match($line, $singleLine)
        $isLegacyHeader = [regex]::IsMatch($line, $legacyHeader)
        if ($single.Success -or $isLegacyHeader) {
            if ($null -ne $pending) {
                if ($pending.timestamps -gt 0 -or $pending.body -eq 0 -or $pending.lastBlank) {
                    Finish-LegacyPanic $pending
                    $pending = $null
                } else {
                    $pending.ambiguous = $true
                    $pending.body++
                    $pending.lastBlank = $false
                    continue
                }
            }
            if ($single.Success) {
                $seconds = 0L
                $utc = [DateTimeOffset]::MinValue; $local = [DateTimeOffset]::MinValue
                $utcText = $single.Groups['utc'].Value; $localText = $single.Groups['local'].Value
                $isoTime = '^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$'
                $valid = [long]::TryParse($single.Groups['epoch'].Value, [ref]$seconds) -and
                    $utcText -cmatch $isoTime -and $localText -cmatch $isoTime -and
                    [DateTimeOffset]::TryParse($utcText, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$utc) -and
                    [DateTimeOffset]::TryParse($localText, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::None, [ref]$local)
                if ($valid -and $utc.Offset -eq [TimeSpan]::Zero -and $utc.ToUnixTimeSeconds() -eq $seconds -and $utc -eq $local) { Add-Panic $single.Groups['epoch'].Value }
                else { Add-Panic $null }
            } else {
                $pending = @{ body=0; lastBlank=$false; timestamps=0; epoch=$null; ambiguous=$false }
            }
            continue
        }
        if ($null -eq $pending) { continue }
        $timestamp = [regex]::Match($line, '^utc_epoch_seconds:\s*(?<epoch>\d+|unavailable)\s*$')
        if ($timestamp.Success) {
            $pending.timestamps++
            $pending.epoch = $timestamp.Groups['epoch'].Value
            if ($pending.timestamps -gt 1) { $pending.ambiguous = $true }
            $pending.lastBlank = $false
        } elseif ($line.Trim().Length -eq 0) {
            $pending.lastBlank = $true
        } else {
            if ($pending.timestamps -gt 0) { $pending.ambiguous = $true }
            $pending.body++
            $pending.lastBlank = $false
        }
    }
    if ($null -ne $pending) { Finish-LegacyPanic $pending }
}
$unknownPanics = $panicSummary.unknown
function Number($v) {
    if ($null -eq $v) { return $null }
    $m = [regex]::Match([string]$v, '^(?:Some\((?<number>-?\d+(?:\.\d+)?)\)|(?<number>-?\d+(?:\.\d+)?))$')
    if ($m.Success) {
        $number = [decimal]0
        if ([decimal]::TryParse($m.Groups['number'].Value, [Globalization.NumberStyles]::AllowLeadingSign -bor [Globalization.NumberStyles]::AllowDecimalPoint, [Globalization.CultureInfo]::InvariantCulture, [ref]$number)) { return $number }
    }
    return $null
}
$results = foreach ($s in $selected) {
    $delta = @{}
    $memorySamples = @($s.memory | Sort-Object time)
    foreach ($name in 'proc_private_mib','proc_ws_mib','rust_heap_mib','rust_heap_peak_mib','movies','audio_sounds','gc_objects','gc_cycles','movies_swept','sounds_unloaded','swf_bytes','bitmap_cpu_bytes','active_bitmap_bytes','active_shape_bytes','audio_bytes','evicted_shapes','evicted_bitmaps','evict_rej_cool','evict_rej_shape','evict_rej_shared','pool_cached_mib','pool_reserved_mib','pool_active_mib','readback_cached_mib','readback_reserved_mib','readback_mib','gc_total_kib') {
        $delta[$name] = $null
        if ($memorySamples.Count -ge 2) {
            $a = Number $memorySamples[0].fields[$name]; $b = Number $memorySamples[$memorySamples.Count - 1].fields[$name]
            if ($null -ne $a -and $null -ne $b) { $delta[$name] = $b - $a }
        }
    }
    $errorRows = @($s.errors.GetEnumerator() | Sort-Object Value -Descending | ForEach-Object { [pscustomobject]@{ template=$_.Key; count=$_.Value } })
    $errorCount = 0; foreach ($row in $errorRows) { $errorCount += $row.count }
    $max = @{}
    foreach ($name in 'total','update','render') { $max[$name] = if ($s.slow.Count) { ($s.slow | Measure-Object -Property $name -Maximum).Maximum } else { $null } }
    [pscustomobject]@{
        runtime_sha256=$s.runtime_sha256; host=$s.host; start=$s.start.ToString('o')
        end=if ($s.end) { $s.end.ToString('o') } else { $null }; end_inferred=$s.end_inferred; exit_code=$s.exit_code
        panic_count=$s.panic_count; panic_without_timestamp=$unknownPanics; ambiguous_lines=$s.ambiguous_lines
        memory=$memorySamples; memory_delta=$delta
        slow_count=$s.slow.Count; slow_max_ms=$max; slow_top10=@($s.slow | Sort-Object total -Descending | Select-Object -First 10)
        error_count=$errorCount; error_templates=$errorRows
    }
}
if ($Json) { ConvertTo-Json -InputObject @($results) -Depth 12 } else {
    foreach ($r in $results) {
        Write-Output ("runtime-sha256={0} start={1} end={2} inferred={3} exit={4}" -f $r.runtime_sha256,$r.start,$r.end,$r.end_inferred,$r.exit_code)
        Write-Output ("panic={0}, panic_without_timestamp={1}, ambiguous_lines={2}" -f $r.panic_count,$r.panic_without_timestamp,$r.ambiguous_lines)
        foreach ($row in $r.memory) { Write-Output $row.line }
        Write-Output ('memory_delta=' + (ConvertTo-Json -InputObject $r.memory_delta -Compress))
        Write-Output ("slow_count={0} max_ms={1}" -f $r.slow_count,(ConvertTo-Json -InputObject $r.slow_max_ms -Compress))
        foreach ($row in $r.slow_top10) { Write-Output $row.line }
        Write-Output ("error_count={0}" -f $r.error_count)
        foreach ($row in $r.error_templates) { Write-Output ("{0} x {1}" -f $row.count,$row.template) }
    }
}
}

function Invoke-MhLocalBuild {
[CmdletBinding()]
param([switch]$KeepOld, [switch]$Force, [switch]$RefreshEnv, [switch]$CheckReuse, [switch]$Profile)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$watch = [Diagnostics.Stopwatch]::StartNew()
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Import-MhDevEnv -Refresh:$RefreshEnv | Out-Null
$commit = (& git.exe -C $repo rev-parse --verify HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $commit -notmatch '^[0-9a-f]{40}$') { throw 'Cannot identify recipe commit.' }
$short = (& git.exe -C $repo rev-parse --short=8 HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $short -notmatch '^[0-9a-f]+$') { throw 'Cannot identify short recipe commit.' }
$dirty = [bool](@(& git.exe -C $repo status --porcelain --untracked-files=normal).Count)
if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect source status.' }
$rustc = (& rustc.exe --version | Select-Object -First 1)
if ($LASTEXITCODE -ne 0 -or -not $rustc) { throw 'Cannot identify rustc version.' }
$cargoFeatures = @()
if ($Profile) { $cargoFeatures += 'tracy_avm' }
$buildFingerprint = Get-MhBuildFingerprint -Profile:$Profile -CargoFeatures $cargoFeatures
$runtimeRoot = Join-Path $repo 'runtime/native'
$runtimeDir = Join-Path $runtimeRoot "local-$short"
$reused = !$Force -and (Test-MhRuntimeReuse -RuntimeDir $runtimeDir -Commit $commit -Dirty $dirty -Rustc $rustc -BuildFingerprint $buildFingerprint)
if ($CheckReuse) { [pscustomobject]@{ Reusable=$reused; Dirty=$dirty; RuntimeDir=$runtimeDir; RecipeCommit=$commit }; return }
if ($reused) {
    $status = @(& git.exe -C $repo status --porcelain --untracked-files=normal)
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
Push-Location -LiteralPath $repo
try {
    $cargoArgs = @('build', '--locked', '--release', '--manifest-path', 'Cargo.toml', '--package', 'ruffle_desktop', '--bin', 'ruffle_desktop', '--target', 'x86_64-pc-windows-msvc')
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
$provenance = [ordered]@{
    source_mode = 'direct-local'; recipe_commit = $commit; source_dirty = $dirty
    profile = [bool]$Profile; cargo_features = @($cargoFeatures)
    rustc_version = $rustc; build_fingerprint = $buildFingerprint; runtime_sha256 = $sha; built_at_utc = [DateTime]::UtcNow.ToString('o')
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
[pscustomobject]@{ RuntimeDir=$runtimeDir; RecipeCommit=$commit; RuntimeSha256=$sha; RuntimeBytes=$bytes }
}

function Invoke-MhNativeBuild {
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or
    $env:GITHUB_REPOSITORY -cne 'lllcc666/ruffle' -or $env:GITHUB_REF -cne 'refs/heads/molehero' -or
    $env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$') {
    throw 'Build requires the authorized GitHub-hosted Windows x64 workflow.'
}
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if ((& git.exe -C $repo rev-parse --verify HEAD).Trim() -cne $env:GITHUB_SHA -or $LASTEXITCODE -ne 0) { throw 'Source checkout does not match the workflow commit.' }
if (@(& git.exe -C $repo status --porcelain --untracked-files=normal).Count -ne 0 -or $LASTEXITCODE -ne 0) { throw 'Source checkout is not clean.' }
$env:SOURCE_DATE_EPOCH = (& git.exe -C $repo show -s --format=%ct HEAD).Trim()
if ($LASTEXITCODE -ne 0) { throw 'Cannot read commit time.' }
$target = 'x86_64-pc-windows-msvc'
$toolchain = "1.99.0-$target"
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $vs) { throw 'Visual Studio 2022 C++ tools not found.' }
& (Join-Path ($vs | Select-Object -First 1) 'Common7/Tools/Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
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

function Invoke-MhDesktopDelivery {
[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$RunId = '',
    [string]$Commit = '',
    [string]$DeliverName = '',
    [string]$RuntimeDir = '',
    [string]$ClientDir = 'D:\new-molehero\Client',
    [switch]$LocalBuild,
    [switch]$Profile,
    [switch]$RunTests,
    [switch]$SkipTests, # Compatibility: tests are skipped by default.
    [switch]$VerifyGameInputs,
    [switch]$Clean,
    [switch]$KeepOldRuntimes
)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$rtRoot = Join-Path $repo 'runtime/native'

if ($Profile -and !$LocalBuild) { throw '-Profile requires -LocalBuild.' }
if (!$DeliverName -and $LocalBuild) {
    $head = (& git.exe -C $repo rev-parse --verify HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $head -notmatch '^[0-9a-f]{40}$') { throw 'Cannot identify recipe commit.' }
    $DeliverName = "摩尔勇士桌面版-字体清晰度与性能工作流优化-$($head.Substring(0, 8)).exe"
}
if ($DeliverName) {
    if ([IO.Path]::GetFileName($DeliverName) -cne $DeliverName -or $DeliverName.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0) { throw 'DeliverName must be a standalone file name.' }
    $candidate = Join-Path $ClientDir (($DeliverName -replace '\.exe$', '') + '.exe')
    if (Test-Path -LiteralPath $candidate) { throw "Refusing to overwrite existing delivery: $candidate" }
}
if ($LocalBuild -and ($RunId -or $Commit -or $RuntimeDir)) { throw 'LocalBuild cannot be combined with RunId, Commit or RuntimeDir.' }
if ($RunId -and $RuntimeDir) { throw 'Use either -RunId or -RuntimeDir.' }
if ($LocalBuild) {
    $p = @{}; if ($KeepOldRuntimes) { $p.KeepOld = $true }; if ($Profile) { $p.Profile = $true }
    $inst = Invoke-MhLocalBuild @p
    $Commit = $inst.RecipeCommit; $RuntimeDir = $inst.RuntimeDir
} elseif ($RunId) {
    $p = @{ RunId = $RunId }; if ($Commit) { $p.Commit = $Commit }; if ($KeepOldRuntimes) { $p.KeepOld = $true }
    $inst = Install-MhActionsBuild @p
    $Commit = $inst.RecipeCommit
} elseif (-not $Commit -and -not $RuntimeDir) {
    $dirs = @(Get-ChildItem -LiteralPath $rtRoot -Directory | Where-Object { $_.Name -match '^([0-9a-f]{40}|local-[0-9a-f]{7,40})$' })
    if ($dirs.Count -ne 1) { throw "Specify -Commit, -RunId or -RuntimeDir (found $($dirs.Count) runtimes in $rtRoot)." }
    $RuntimeDir = $dirs[0].FullName
}
if ($RuntimeDir) {
    $runtime = Get-Item -LiteralPath $RuntimeDir
    if (-not $runtime.PSIsContainer) { throw 'RuntimeDir must be an installed runtime directory.' }
    if ($runtime.Name -match '^[0-9a-fA-F]{40}$') {
        $directoryCommit = $runtime.Name
    } elseif ($runtime.Name -match '^local-([0-9a-fA-F]{7,40})$') {
        $shortCommit = $Matches[1]
        $provenance = Get-Content -Raw -LiteralPath (Join-Path $runtime.FullName 'provenance.json') | ConvertFrom-Json
        if ($provenance.source_mode -cne 'direct-local' -or $provenance.recipe_commit -notmatch '^[0-9a-f]{40}$' -or
            -not $provenance.recipe_commit.StartsWith($shortCommit, [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Invalid local runtime provenance.'
        }
        $directoryCommit = $provenance.recipe_commit
    } else { throw 'RuntimeDir must be a 40-hex or local-<short-commit> runtime directory.' }
    if ($Commit -and $Commit -ine $directoryCommit) { throw 'RuntimeDir does not match Commit.' }
    $Commit = $directoryCommit; $RuntimeDir = $runtime.FullName
}
if ($Commit -notmatch '^[0-9a-fA-F]{40}$') { throw 'Commit must be a 40-digit hexadecimal SHA.' }
if (-not $RuntimeDir) { $RuntimeDir = Join-Path $rtRoot $Commit }

if (-not $DeliverName) { $DeliverName = "摩尔勇士桌面版-字体清晰度与性能工作流优化-$($Commit.Substring(0, 8).ToLowerInvariant()).exe" }
$candidate = Join-Path $ClientDir (($DeliverName -replace '\.exe$', '') + '.exe')
if (Test-Path -LiteralPath $candidate) { throw "Refusing to overwrite existing delivery: $candidate" }
if ($DeliverName -and ([IO.Path]::GetFileName($DeliverName) -cne $DeliverName -or $DeliverName.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0)) {
    throw 'DeliverName must be a standalone file name.'
}
if ($RunTests -and $SkipTests) { throw 'RunTests and SkipTests cannot be combined.' }

if ($VerifyGameInputs) {
    $rows = @(Import-Csv -LiteralPath (Join-Path $repo 'docs/audit-data/desktop-client-input-baseline.tsv') -Delimiter ([string][char]9))
    if ($rows.Count -ne 12) { throw "Expected 12 game baseline inputs, found $($rows.Count)." }
    foreach ($r in $rows) {
        $p = Join-Path $ClientDir $r.relative_path
        if ((Get-Item -LiteralPath $p).Length -ne [long]$r.size_bytes -or (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() -cne $r.sha256.ToLowerInvariant()) {
            throw "Game baseline mismatch: $($r.relative_path)"
        }
    }
    Write-Output "BASELINE_VERIFIED=$($rows.Count)/$($rows.Count)"
}

if ($RunTests) {
    & (Join-Path $repo 'launcher/client/tests/run-shell-paths-test.ps1'); if ($LASTEXITCODE -ne 0) { throw 'shell_paths_test failed' }
    & (Join-Path $repo 'launcher/client/tests/run-webview2-fixture.ps1'); if ($LASTEXITCODE -ne 0) { throw 'webview2_fixture failed' }
}

$rtExe = Join-Path $RuntimeDir 'ruffle.exe'
if (-not (Test-Path -LiteralPath $rtExe -PathType Leaf)) { $rtExe = Join-Path $RuntimeDir 'ruffle-molehero-native-v0.8.0-win64.exe' }
$rtSha = (Get-FileHash -LiteralPath $rtExe -Algorithm SHA256).Hash.ToLowerInvariant()
$buildName = 'desktop-de2bf33f'; $buildDir = Join-Path $repo "build/$buildName"
$wv2Sdk = (Resolve-Path (Join-Path $repo 'tools/dependencies/webview2-1.0.3595.46')).Path
$cmake = if (Get-Command cmake.exe -ErrorAction SilentlyContinue) { 'cmake.exe' } else {
    $pf86 = [Environment]::GetFolderPath('ProgramFilesX86')
    $vs = (& (Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe') -latest -products * -version '[17.1,18.0)' -property installationPath | Select-Object -First 1).Trim()
    Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
}
$rtSlash = $rtExe -replace '\\', '/'; $wv2Slash = $wv2Sdk -replace '\\', '/'
$sourceSlash = (Join-Path $repo 'launcher/client') -replace '\\', '/'
$configure = $Clean -or !(Test-MhCmakeReuse $buildDir $RuntimeDir $rtSlash $rtSha $wv2Slash $sourceSlash)
if ($configure) {
    & $cmake -S (Join-Path $repo 'launcher/client') -B $buildDir -G 'Visual Studio 17 2022' -A x64 "-DMOLEHERO_RUFFLE_EXE=$rtSlash" "-DMOLEHERO_RUFFLE_SHA=$rtSha" "-DMOLEHERO_WEBVIEW2_SDK=$wv2Slash"
    if ($LASTEXITCODE -ne 0) { throw 'cmake configure failed' }
} else { Write-Host 'CMAKE_CONFIGURE_REUSED=1' }
$buildArgs = @('--build', $buildDir, '--config', 'Release', '--target', 'MoleHeroDesktop')
if ($Clean) { $buildArgs += '--clean-first' }
& $cmake @buildArgs
if ($LASTEXITCODE -ne 0) { throw 'cmake build failed' }

$builtExe = Join-Path $buildDir 'Release/MoleHeroDesktop.exe'
Test-MhEmbeddedResources -Exe $builtExe -RuntimeExe $rtExe -RuntimeSha256 $rtSha -RuntimeLicense (Join-Path $repo 'launcher/client/RUFFLE-LICENSE.md') -UiHtml (Join-Path $repo 'launcher/client/ui/index.html') -WebLicense (Join-Path $wv2Sdk 'LICENSE.txt') -WebNotice (Join-Path $wv2Sdk 'NOTICE.txt')

$builtSha = (Get-FileHash -LiteralPath $builtExe -Algorithm SHA256).Hash.ToLowerInvariant()
$builtBytes = (Get-Item -LiteralPath $builtExe).Length
$artDir = Join-Path $repo 'artifacts'; [void][IO.Directory]::CreateDirectory($artDir)
$artExe = Join-Path $artDir 'MoleHeroDesktop.exe'; [IO.File]::Copy($builtExe, $artExe, $true)

if (-not $KeepOldRuntimes) {
    Get-ChildItem -LiteralPath $rtRoot -Directory | Where-Object { $_.Name -match '^([0-9a-f]{40}|local-[0-9a-f]{7,40})$' -and $_.FullName -ine $RuntimeDir } | ForEach-Object {
        Remove-Item -LiteralPath $_.FullName -Recurse -Force
    }
}
Get-ChildItem -LiteralPath (Join-Path $repo 'build') -Directory -Filter 'desktop-*' | Where-Object { $_.Name -ne $buildName } | ForEach-Object {
    Remove-Item -LiteralPath $_.FullName -Recurse -Force
}
$delivered = $null
if ($DeliverName) {
    $delivered = Join-Path $ClientDir (($DeliverName -replace '\.exe$', '') + '.exe')
    [IO.File]::Copy($builtExe, $delivered, $false)
}
$exePath = if ($delivered) { $delivered } else { $artExe }
Write-Host "EXE_PATH=$exePath"; Write-Host "EXE_BYTES=$builtBytes"; Write-Host "EXE_SHA256=$builtSha"
[pscustomobject]@{ Commit=$Commit; RuntimeSha256=$rtSha; ExeBytes=$builtBytes; ExeSha256=$builtSha; Artifact=$artExe; Delivered=$delivered }
}

function Install-MhActionsBuild {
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
$exeName = 'ruffle-molehero-native-v0.8.0-win64.exe'; $manifestName = 'provenance.json'; $maxExeBytes = 256MB; $maxManifestBytes = 64KB
function Assert-NoReparse([string]$p) { if ((Test-Path -LiteralPath $p) -and ([IO.File]::GetAttributes($p) -band ([IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Device)) -ne 0) { throw "Reparse points/devices disallowed: $p" } }
function Get-Sha256([string]$p) { Get-MhSha256 $p }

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
                if ((Get-Sha256 $downloadedZip) -cne $Matches[1].ToLowerInvariant()) { throw 'Downloaded artifact ZIP SHA-256 mismatch.' }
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
        if ((Get-Sha256 $p) -cne $exp) { throw 'Executable SHA-256 does not match provenance.' }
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
}

function Test-MhEmbeddedResources {
[CmdletBinding(PositionalBinding = $false)]
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$RuntimeExe, [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$RuntimeSha256, [Parameter(Mandatory)][string]$RuntimeLicense, [Parameter(Mandatory)][string]$UiHtml, [Parameter(Mandatory)][string]$WebLicense, [Parameter(Mandatory)][string]$WebNotice)
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$native = $null
foreach ($assembly in [AppDomain]::CurrentDomain.GetAssemblies()) {
    if ($assembly.GetName().Name -ceq 'MoleHeroRes.Dynamic') { $native = $assembly.GetType('MoleHeroRes.Native'); break }
}
if (!$native) {
    $assembly = [Reflection.Emit.AssemblyBuilder]::DefineDynamicAssembly([Reflection.AssemblyName]::new('MoleHeroRes.Dynamic'), [Reflection.Emit.AssemblyBuilderAccess]::Run)
    $type = $assembly.DefineDynamicModule('native').DefineType('MoleHeroRes.Native', [Reflection.TypeAttributes]'Public, Abstract, Sealed')
    $functions = @(
        @{ name='LoadLibraryExW'; result=[IntPtr]; args=[type[]]@([string],[IntPtr],[uint32]) },
        @{ name='FindResourceW'; result=[IntPtr]; args=[type[]]@([IntPtr],[IntPtr],[IntPtr]) },
        @{ name='SizeofResource'; result=[uint32]; args=[type[]]@([IntPtr],[IntPtr]) },
        @{ name='LoadResource'; result=[IntPtr]; args=[type[]]@([IntPtr],[IntPtr]) },
        @{ name='LockResource'; result=[IntPtr]; args=[type[]]@([IntPtr]) },
        @{ name='FreeLibrary'; result=[bool]; args=[type[]]@([IntPtr]) }
    )
    foreach ($f in $functions) {
        $method = $type.DefinePInvokeMethod($f.name, 'kernel32.dll', [Reflection.MethodAttributes]'Public, Static, PinvokeImpl', [Reflection.CallingConventions]::Standard, $f.result, $f.args, [Runtime.InteropServices.CallingConvention]::Winapi, [Runtime.InteropServices.CharSet]::Unicode)
        $method.SetImplementationFlags($method.GetMethodImplementationFlags() -bor [Reflection.MethodImplAttributes]::PreserveSig)
    }
    $native = $type.CreateType()
}
$checks = @(@{Id=1001;Name='runtime executable';Path=$RuntimeExe}, @{Id=1002;Name='runtime license';Path=$RuntimeLicense}, @{Id=1003;Name='desktop ui html';Path=$UiHtml}, @{Id=1004;Name='webview2 license';Path=$WebLicense}, @{Id=1005;Name='webview2 notice';Path=$WebNotice})
$exePath = (Resolve-Path -LiteralPath $Exe).Path; Write-Output "checking $exePath"
$module = $native::LoadLibraryExW($exePath, [IntPtr]::Zero, 2)
if ($module -eq [IntPtr]::Zero) { throw 'Could not load the executable as a data file.' }
$sha = [Security.Cryptography.SHA256]::Create()
try {
    $failed = 0
    foreach ($c in $checks) {
        $info = $native::FindResourceW($module, [IntPtr]::new($c.Id), [IntPtr]::new(10))
        if ($info -eq [IntPtr]::Zero) { throw "RCDATA resource $($c.Id) was not found." }
        $size = [int]$native::SizeofResource($module, $info)
        $ptr = $native::LockResource($native::LoadResource($module, $info))
        if ($size -le 0 -or $ptr -eq [IntPtr]::Zero) { throw "RCDATA resource $($c.Id) could not be read." }
        $bytes = [byte[]]::new($size); [Runtime.InteropServices.Marshal]::Copy($ptr, $bytes, 0, $size)
        $embedded = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant()
        $source = if ($c.Id -eq 1001 -and $RuntimeSha256) { $RuntimeSha256.ToLowerInvariant() } else { (Get-FileHash -LiteralPath $c.Path -Algorithm SHA256).Hash.ToLowerInvariant() }
        if ($embedded -ceq $source) { Write-Output "resource $($c.Id) ($($c.Name)) ok sha256=$embedded" }
        else { $failed++; Write-Output "resource $($c.Id) ($($c.Name)) MISMATCH embedded=$embedded source=$source" }
    }
    if ($failed -ne 0) { throw "$failed embedded resource(s) did not match their inputs." }
    Write-Output 'all embedded resources match their inputs'
} finally { $sha.Dispose(); [void]$native::FreeLibrary($module) }
}

function Get-MhDoctor {
    $root = $script:Repo
    $state = @(& git.exe -C $root status --porcelain --untracked-files=normal)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect git status.' }
    $paths = @('build/.env-cache.json','build/ruffle-cargo-home','build/ruffle-final-fresh-check','build/desktop-de2bf33f','runtime/native','artifacts/MoleHeroDesktop.exe')
    [pscustomobject]@{ Root=$root; PowerShell=$PSVersionTable.PSVersion.ToString(); GitDirty=$state; FixedPaths=@($paths | ForEach-Object { [pscustomobject]@{ Path=$_; Exists=(Test-Path -LiteralPath (Join-Path $root $_)) } }); FreeBytes=(Get-PSDrive -Name ([IO.Path]::GetPathRoot($root).Substring(0,1))).Free }
}
function Invoke-MhTests {
    [CmdletBinding()]
    param([switch]$Core, [switch]$Audio, [switch]$Wgpu, [switch]$Dx12, [switch]$HostTests, [switch]$Scripts, [switch]$All, [switch]$RefreshEnv)
    $root = $script:Repo
if (!$Core -and !$Audio -and !$Wgpu -and !$Dx12 -and !$HostTests -and !$Scripts -and !$All) { throw 'Select at least one test group.' }
if ($All) { $Core=$true; $Audio=$true; $Wgpu=$true; $Dx12=$true; $HostTests=$true; $Scripts=$true }
if ($Scripts) {
    foreach ($name in 'test-client-resources.ps1','test-frame-diagnostics.ps1','test-mh.ps1') { & (Join-Path $PSScriptRoot "audit/$name"); if (!$?) { throw "Test failed: $name" } }
}
if ($HostTests) {
    foreach ($name in 'run-shell-paths-test.ps1','run-webview2-fixture.ps1') { & (Join-Path $root "launcher/client/tests/$name"); if (!$?) { throw "Test failed: $name" } }
}
if ($Core -or $Audio -or $Wgpu -or $Dx12) {
    Import-MhDevEnv -Refresh:$RefreshEnv | Out-Null
    Push-Location -LiteralPath $root
    try {
        $packages = @()
        if ($Core) { $packages += '-p','ruffle_core' }
        if ($Wgpu) { $packages += '-p','ruffle_render_wgpu' }
        if ($packages.Count) { & cargo.exe test --offline --locked @packages --lib; if ($LASTEXITCODE -ne 0) { throw 'Core or wgpu tests failed.' } }
        if ($Audio -and !$Core) { & cargo.exe test --offline --locked -p ruffle_core --lib audio; if ($LASTEXITCODE -ne 0) { throw 'Audio tests failed.' } }
        if ($Dx12) {
            $previous = $env:WGPU_BACKEND; $env:WGPU_BACKEND = 'dx12'
            try { & cargo.exe test --offline --locked -p ruffle_render_wgpu --lib gpu_ -- --ignored; if ($LASTEXITCODE -ne 0) { throw 'DX12 tests failed.' } }
            finally { $env:WGPU_BACKEND = $previous }
        }
    } finally { Pop-Location }
}
}

Export-ModuleMember -Function Import-MhDevEnv, Get-MhSha256, Test-MhRuntimeReuse, Test-MhCmakeReuse, Get-MhBuildFingerprint, Get-MhLogs, Invoke-MhLocalBuild, Invoke-MhNativeBuild, Invoke-MhDesktopDelivery, Install-MhActionsBuild, Test-MhEmbeddedResources, Get-MhDoctor, Invoke-MhTests
