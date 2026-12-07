#Requires -Version 7.0
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$fixture = Join-Path $repo 'build/fixture-mh-logs'
if (Test-Path -LiteralPath $fixture) { throw "Fixture already exists: $fixture" }
$old = $env:LOCALAPPDATA
try {
    $dir = Join-Path $fixture 'MoleHeroRuffle/Desktop/cache/log'
    [void][IO.Directory]::CreateDirectory($dir); $env:LOCALAPPDATA = $fixture
    $hash = 'a' * 64; $hostText = @(
        "[2026-12-07 23:00:00] runtime-sha256=$hash host=D:\app.exe",
        "[2026-12-07 23:01:00] runtime-sha256=$hash host=D:\app.exe exit-code-dec=0 exit-code=0x00000000",
        "[2026-12-07 23:02:00] runtime-sha256=$hash host=D:\app.exe",
        "[2026-12-07 23:03:00] runtime-sha256=$hash host=D:\app.exe exit-code-dec=0 exit-code=0x00000000"
    )
    [IO.File]::WriteAllLines((Join-Path $dir 'host.log'), $hostText, [Text.Encoding]::Unicode)
    $log = @(
        '2026-12-07T14:59:59Z INFO x: Memory stats: movies=999',
        '2026-12-07T15:00:01Z INFO x: Memory stats: movies=3 audio_sounds=Some(2) gc_objects=10 proc_private_mib=5.0 mm=SECRET1]LEAK)&x=1',
        '2026-12-07T15:00:59Z INFO x: Memory stats: movies=5 audio_sounds=Some(4) gc_objects=30 proc_private_mib=8.5',
        '2026-12-07T15:00:15Z WARN x: Slow frame: total=150.0ms update=100.0ms render=50.0ms frames=1',
        '2026-12-07T15:00:30Z ERROR x: failure "http://example.invalid/?mm=SECRET2&n=1"',
        '2026-12-07T15:01:02Z ERROR x: excluded'
    )
    [IO.File]::WriteAllLines((Join-Path $dir 'ruffle.log'), $log, [Text.UTF8Encoding]::new($false))
    $panicTime = [DateTimeOffset]::Parse('2026-12-07T15:00:20Z').ToUnixTimeSeconds()
    [IO.File]::WriteAllLines((Join-Path $dir 'runtime-panic.log'), @('thread panicked at fixture', "utc_epoch_seconds: $panicTime", 'thread panicked at no timestamp'))
    $tool = Join-Path $repo 'tools/mh.ps1'
    $json = & $tool logs -Session 2 -Json
    if (($json -join '') -match 'SECRET[12]|LEAK') { throw 'Sensitive parameter leaked.' }
    $result = @($json | ConvertFrom-Json)[0]
    if ($result.runtime_sha256 -ne $hash -or $result.exit_code -ne 0 -or @($result.memory).Count -ne 2 -or $result.memory_delta.movies -ne 2 -or $result.memory_delta.audio_sounds -ne 2 -or $result.memory_delta.gc_objects -ne 20 -or $result.memory_delta.proc_private_mib -ne 3.5) { throw 'Incorrect session or memory summary.' }
    if ($result.panic_count -ne 1 -or $result.panic_without_timestamp -ne 1 -or $result.slow_count -ne 1 -or $result.slow_max_ms.total -ne 150 -or $result.error_count -ne 1) { throw 'Incorrect event summary.' }
    $all = @(& $tool logs -AllSessions -Json | ConvertFrom-Json)
    if ($all.Count -ne 2 -or $all[1].error_count -ne 0 -or $all[1].slow_count -ne 0 -or @($all[1].memory).Count -ne 0) { throw 'Empty session returned incorrect results.' }
    Write-Output 'Workflow log tests passed.'
} finally {
    $env:LOCALAPPDATA = $old
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}

#Requires -Version 7.0
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$fixture = Join-Path $repo 'build/fixture-mh-reuse'
if (Test-Path -LiteralPath $fixture) { throw "Fixture already exists: $fixture" }
Import-Module (Join-Path $repo 'tools/mh.psm1') -Force
try {
    [void][IO.Directory]::CreateDirectory($fixture)
    $exe = Join-Path $fixture 'ruffle.exe'; $provenance = Join-Path $fixture 'provenance.json'
    [IO.File]::WriteAllText($exe, 'not an executable; fingerprint fixture')
    $commit = 'a' * 40; $fingerprint = 'b' * 64; $rustc = 'rustc fixture'
    $record = @{ source_mode='direct-local'; recipe_commit=$commit; source_dirty=$false; rustc_version=$rustc; build_fingerprint=$fingerprint; runtime_sha256=(Get-MhSha256 $exe) }
    [IO.File]::WriteAllText($provenance, ($record | ConvertTo-Json))
    if (!(Test-MhRuntimeReuse $fixture $commit $false $rustc $fingerprint)) { throw 'Matching clean source was not reusable.' }
    if ((Test-MhRuntimeReuse $fixture $commit $true $rustc $fingerprint) -or (Test-MhRuntimeReuse $fixture $commit $false 'other' $fingerprint) -or (Test-MhRuntimeReuse $fixture $commit $false $rustc ('c' * 64))) { throw 'Dirty source or changed toolchain was reused.' }
    [void]$record.Remove('build_fingerprint'); [IO.File]::WriteAllText($provenance, ($record | ConvertTo-Json))
    if (Test-MhRuntimeReuse $fixture $commit $false $rustc $fingerprint) { throw 'Legacy provenance must not be reused.' }
    $cmake = Join-Path $fixture 'cmake'
    [void][IO.Directory]::CreateDirectory($cmake)
    [IO.File]::WriteAllText((Join-Path $cmake 'MoleHeroDesktop.vcxproj'), '')
    $cacheLines = @('MOLEHERO_RUFFLE_EXE:FILEPATH=runtime', "MOLEHERO_RUFFLE_SHA:STRING=$fingerprint",
        'MOLEHERO_WEBVIEW2_SDK:PATH=sdk', 'CMAKE_HOME_DIRECTORY:INTERNAL=source',
        'CMAKE_GENERATOR:INTERNAL=Visual Studio 17 2022', 'CMAKE_GENERATOR_PLATFORM:INTERNAL=x64')
    $cmakeCache = Join-Path $cmake 'CMakeCache.txt'
    [IO.File]::WriteAllLines($cmakeCache, $cacheLines)
    $record.build_fingerprint = $fingerprint
    $record.runtime_sha256 = $fingerprint
    [IO.File]::WriteAllText($provenance, ($record | ConvertTo-Json))
    if (!(Test-MhCmakeReuse $cmake $fixture 'runtime' $fingerprint 'sdk' 'source')) { throw 'Matching CMake cache was not reusable.' }
    if (Test-MhCmakeReuse $cmake $fixture 'other' $fingerprint 'sdk' 'source') { throw 'Changed CMake inputs were reused.' }
    [IO.File]::AppendAllText($cmakeCache, [Environment]::NewLine + 'CMAKE_SUPPRESS_REGENERATION:BOOL=ON' + [Environment]::NewLine)
    if (Test-MhCmakeReuse $cmake $fixture 'runtime' $fingerprint 'sdk' 'source') { throw 'Disabled CMake regeneration was reused.' }
    $existing = Join-Path $fixture 'existing.exe'
    [IO.File]::WriteAllText($existing, 'do not overwrite')
    $before = Get-MhSha256 $existing
    $rejected = $false
    try { & (Join-Path $repo 'tools/deliver-desktop.ps1') -ClientDir $fixture -DeliverName 'existing.exe' -LocalBuild } catch { $rejected = $_.Exception.Message -like 'Refusing to overwrite*' }
    if (!$rejected -or (Get-MhSha256 $existing) -cne $before) { throw 'Existing delivery was not safely rejected.' }
    $envState = Import-MhDevEnv
    $oldPath = $env:Path
    if ((Import-MhDevEnv).Cache -ne 'hit' -or $oldPath -cne $env:Path) { throw 'Warm environment cache changed PATH.' }
    $originalHome = $env:JAVA_HOME
    $pathRejected = $false
    try {
        $env:JAVA_HOME = Join-Path $fixture 'missing-java'
        try { Import-MhDevEnv | Out-Null } catch { $pathRejected = $_.Exception.Message -like 'Missing tool:*' }
    } finally { $env:JAVA_HOME = $originalHome }
    if (!$pathRejected) { throw 'Changed JAVA_HOME incorrectly reused the cache.' }
    $cachePath = $envState.CachePath
    $savedCache = [IO.File]::ReadAllText($cachePath)
    try {
        $envData = $savedCache | ConvertFrom-Json -AsHashtable
        $envData.key.java_ticks = [long]$envData.key.java_ticks - 1
        [IO.File]::WriteAllText($cachePath, ($envData | ConvertTo-Json -Depth 6))
        if ((Import-MhDevEnv).Cache -ne 'rebuilt') { throw 'Changed tool timestamp did not invalidate the cache.' }
    } finally { [IO.File]::WriteAllText($cachePath, $savedCache) }
    Write-Output 'Workflow reuse, environment and delivery tests passed.'
} finally { if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force } }
