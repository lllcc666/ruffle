#Requires -Version 7.0
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$fixture = Join-Path $PSScriptRoot '.fixture-mh-logs'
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
    $ledgerNames = @('proc_private_mib','proc_ws_mib','rust_heap_mib','rust_heap_peak_mib','movies','audio_sounds','gc_objects','gc_cycles','movies_swept','sounds_unloaded','swf_bytes','bitmap_cpu_bytes','active_bitmap_bytes','active_shape_bytes','audio_bytes','evicted_shapes','evicted_bitmaps','evict_rej_cool','evict_rej_shape','evict_rej_shared','pool_cached_mib','pool_reserved_mib','pool_active_mib','readback_cached_mib','readback_reserved_mib','readback_mib','gc_total_kib')
    $firstFields = [ordered]@{}; $lastFields = [ordered]@{}
    foreach ($name in $ledgerNames) { $firstFields[$name] = '10'; $lastFields[$name] = '13' }
    $firstFields.movies='3'; $lastFields.movies='5'; $firstFields.audio_sounds='Some(2)'; $lastFields.audio_sounds='Some(4)'
    $firstFields.gc_objects='10'; $lastFields.gc_objects='30'; $firstFields.proc_private_mib='5.0'; $lastFields.proc_private_mib='8.5'
    $firstFields.swf_bytes='9007199254740993'; $lastFields.swf_bytes='9007199254740995'
    $firstFields.readback_cached_mib='10.0004'; $lastFields.readback_cached_mib='10.0006'
    $firstFields.gc_total_kib='unavailable'; $lastFields.pool_active_mib='unavailable'; $firstFields.readback_mib='None'
    $firstFields.Remove('rust_heap_mib'); $lastFields.Remove('rust_heap_peak_mib')
    $firstMemory = ($firstFields.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' '
    $lastMemory = ($lastFields.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' '
    $log = @(
        '2026-12-07T14:59:59Z INFO x: Memory stats: movies=999',
        "2026-12-07T15:00:59Z INFO x: Memory stats: $lastMemory",
        "2026-12-07T15:00:01Z INFO x: Memory stats: $firstMemory mm=SECRET1]LEAK)&x=1",
        '2026-12-07T15:00:15Z WARN x: Slow frame: total=150.0ms update=100.0ms render=50.0ms frames=1',
        '2026-12-07T15:00:16Z WARN x: Slow frame: total=160.0ms update=115.0ms render=45.0ms frames=2 player_id=1 seq=77 ticks=2 upd(timeline=12.5ms) rnd(submit=4.0ms)',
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
    $expectedNull = @('gc_total_kib','pool_active_mib','readback_mib','rust_heap_mib','rust_heap_peak_mib')
    foreach ($name in $ledgerNames) {
        if ($name -notin $result.memory_delta.PSObject.Properties.Name) { throw "Missing memory delta: $name" }
        $expected = if ($name -in $expectedNull) { $null } elseif ($name -in @('movies','audio_sounds','swf_bytes')) { 2 } elseif ($name -eq 'gc_objects') { 20 } elseif ($name -eq 'proc_private_mib') { 3.5 } elseif ($name -eq 'readback_cached_mib') { 0.0002 } else { 3 }
        if ($result.memory_delta.$name -ne $expected) { throw "Incorrect memory delta: $name" }
    }
    if ($result.panic_count -ne 1 -or $result.panic_without_timestamp -ne 1 -or $result.slow_count -ne 2 -or $result.slow_max_ms.total -ne 160 -or $result.error_count -ne 1) { throw 'Incorrect event summary.' }
    if ($result.slow_top10[0].frames -ne 2 -or $result.slow_top10[0].breakdown -cne 'player_id=1 seq=77 ticks=2 upd(timeline=12.5ms) rnd(submit=4.0ms)' -or $null -ne $result.slow_top10[1].breakdown) { throw 'Slow-frame breakdown was not preserved.' }
    $all = @(& $tool logs -AllSessions -Json | ConvertFrom-Json)
    if ($all.Count -ne 2 -or $all[1].error_count -ne 0 -or $all[1].slow_count -ne 0 -or @($all[1].memory).Count -ne 0) { throw 'Empty session returned incorrect results.' }
    $panicFile = Join-Path $dir 'runtime-panic.log'
    $assertPanicCase = { param([string]$name, [string[]]$records, [int]$count, [int]$unknown)
        [IO.File]::WriteAllLines($panicFile, $records, [Text.UTF8Encoding]::new($false))
        $actual = @(& $tool logs -Session 2 -Json | ConvertFrom-Json)[0]
        if ($actual.panic_count -ne $count -or $actual.panic_without_timestamp -ne $unknown) {
            throw "Incorrect panic result for $($name): $($actual.panic_count), $($actual.panic_without_timestamp)"
        }
    }
    $single = '[molehero-panic] pid=123 utc_epoch_seconds={0} utc=2026-12-07T15:00:20Z local=2026-12-07T23:00:20+08:00 location=desktop/src/main.rs:12 message="escaped\nthread ''forged'' panicked at payload"' -f $panicTime
    & $assertPanicCase 'new format and orphan timestamp' @("utc_epoch_seconds: $panicTime", 'prefix Game process 99 panicked at None', $single) 1 0
    & $assertPanicCase 'new ruffle-host format' @($single.Replace('[molehero-panic]', '[ruffle-host-panic]')) 1 0
    $mismatch = $single.Replace('23:00:20+08:00', '23:00:21+08:00')
    & $assertPanicCase 'mismatched timestamps' @($mismatch) 0 1
    $fractionMismatch = $single.Replace('15:00:20Z', '15:00:20.100Z').Replace('23:00:20+08:00', '23:00:20.200+08:00')
    & $assertPanicCase 'mismatched fractional timestamps' @($fractionMismatch) 0 1
    $nonIso = $single.Replace('2026-12-07T15:00:20Z', '12/07/2026T15:00:20Z')
    & $assertPanicCase 'non-ISO timestamp' @($nonIso) 0 1
    $overflow = $single.Replace("utc_epoch_seconds=$panicTime", 'utc_epoch_seconds=18446744073709551615')
    & $assertPanicCase 'out-of-range timestamp' @($overflow) 0 1
    $legacy = @('Game process 7 panicked at None', 'wgpu error: mapping failed', "utc_epoch_seconds: $panicTime", "thread 'main' panicked at fixture", "utc_epoch_seconds: $panicTime")
    & $assertPanicCase 'timestamped legacy records' $legacy 2 0
    $fake = @('Game process 7 panicked at None', 'wgpu error: multiline payload', "thread 'forged' panicked at fixture", "utc_epoch_seconds: $panicTime", "utc_epoch_seconds: $panicTime")
    & $assertPanicCase 'forged legacy header and timestamps' $fake 0 1
    $fakeTimestamp = @('Game process 7 panicked at None', 'wgpu error: multiline payload', "utc_epoch_seconds: $panicTime", "utc_epoch_seconds: $panicTime")
    & $assertPanicCase 'multiple timestamp lines' $fakeTimestamp 0 1
    & $assertPanicCase 'missing legacy timestamps' @('Game process 7 panicked at None', 'wgpu error: old record', '', 'Game process 8 panicked at None') 0 2
    Write-Output 'Workflow log tests passed.'
} finally {
    $env:LOCALAPPDATA = $old
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}

#Requires -Version 7.0
$ErrorActionPreference = 'Stop'; Set-StrictMode -Version Latest
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$fixture = Join-Path $PSScriptRoot '.fixture-mh-reuse'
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
    # Dual-repo: Get-MhRuffleRepo default + env override; reuse keyed on the Ruffle commit/dirty.
    $expectedRuffle = [IO.Path]::GetFullPath((Join-Path $repo '../new-ruffle'))
    if ((Get-MhRuffleRepo) -ine $expectedRuffle) { throw 'Default Ruffle repo path wrong.' }
    $oldRuffleRoot = $env:MOLEHERO_RUFFLE_ROOT
    try {
        $env:MOLEHERO_RUFFLE_ROOT = Join-Path $fixture 'alt-ruffle-root'
        if ((Get-MhRuffleRepo) -ine [IO.Path]::GetFullPath($env:MOLEHERO_RUFFLE_ROOT)) { throw 'MOLEHERO_RUFFLE_ROOT override ignored.' }
    } finally { $env:MOLEHERO_RUFFLE_ROOT = $oldRuffleRoot }
    $record.build_fingerprint = $fingerprint
    $record['ruffle_commit'] = $commit; $record['ruffle_dirty'] = $false
    $record['molehero_commit'] = ('d' * 40); $record['molehero_dirty'] = $true
    [IO.File]::WriteAllText($provenance, ($record | ConvertTo-Json))
    if (!(Test-MhRuntimeReuse $fixture $commit $false $rustc $fingerprint)) { throw 'Ruffle-commit-keyed reuse failed.' }
    if (Test-MhRuntimeReuse $fixture $commit $true $rustc $fingerprint) { throw 'Dirty Ruffle source must not be reusable.' }
    $cmake = Join-Path $fixture 'cmake'
    [void][IO.Directory]::CreateDirectory($cmake)
    [IO.File]::WriteAllText((Join-Path $cmake 'MoleHeroDesktop.vcxproj'), '')
    $srcDir = Join-Path $fixture 'src'
    [void][IO.Directory]::CreateDirectory((Join-Path $srcDir 'ui'))
    [IO.File]::WriteAllText((Join-Path $srcDir 'ui/index.html'), 'ui-fixture')
    [IO.File]::WriteAllText((Join-Path $srcDir 'RUFFLE-LICENSE.md'), 'license-fixture')
    [void][IO.Directory]::CreateDirectory((Join-Path $srcDir 'assets'))
    [IO.File]::WriteAllText((Join-Path $srcDir 'assets/molehero.ico'), 'icon-fixture')
    [IO.File]::WriteAllText((Join-Path $srcDir 'CMakeLists.txt'), 'cmake fixture')
    $rcLine = '// sha256: ' + $fingerprint + ' ' + (Get-MhSha256 (Join-Path $srcDir 'RUFFLE-LICENSE.md')) + ' ' + (Get-MhSha256 (Join-Path $srcDir 'ui/index.html')) + ' ' + ('d' * 64) + ' ' + ('e' * 64) + ' ' + (Get-MhSha256 (Join-Path $srcDir 'assets/molehero.ico'))
    [IO.File]::WriteAllText((Join-Path $cmake 'client_embedded.rc'), $rcLine + [Environment]::NewLine)
    [IO.File]::SetLastWriteTimeUtc((Join-Path $srcDir 'CMakeLists.txt'), [DateTime]::UtcNow.AddMinutes(-5))
    $cacheLines = @('MOLEHERO_RUFFLE_EXE:FILEPATH=runtime', "MOLEHERO_RUFFLE_SHA:STRING=$fingerprint",
        'MOLEHERO_WEBVIEW2_SDK:PATH=sdk', "CMAKE_HOME_DIRECTORY:INTERNAL=$srcDir",
        'CMAKE_GENERATOR:INTERNAL=Visual Studio 17 2022', 'CMAKE_GENERATOR_PLATFORM:INTERNAL=x64')
    $cmakeCache = Join-Path $cmake 'CMakeCache.txt'
    [IO.File]::WriteAllLines($cmakeCache, $cacheLines)
    $record.build_fingerprint = $fingerprint
    $record.runtime_sha256 = $fingerprint
    [IO.File]::WriteAllText($provenance, ($record | ConvertTo-Json))
    if (!(Test-MhCmakeReuse $cmake $fixture 'runtime' $fingerprint 'sdk' $srcDir)) { throw 'Matching CMake cache was not reusable.' }
    [IO.File]::WriteAllText((Join-Path $srcDir 'ui/index.html'), 'ui-fixture-changed')
    if (Test-MhCmakeReuse $cmake $fixture 'runtime' $fingerprint 'sdk' $srcDir) { throw 'Stale embedded UI was reused.' }
    [IO.File]::WriteAllText((Join-Path $srcDir 'ui/index.html'), 'ui-fixture')
    [IO.File]::WriteAllText((Join-Path $srcDir 'assets/molehero.ico'), 'icon-fixture-changed')
    if (Test-MhCmakeReuse $cmake $fixture 'runtime' $fingerprint 'sdk' $srcDir) { throw 'Stale embedded icon was reused.' }
    [IO.File]::WriteAllText((Join-Path $srcDir 'assets/molehero.ico'), 'icon-fixture')
    if (Test-MhCmakeReuse $cmake $fixture 'other' $fingerprint 'sdk' $srcDir) { throw 'Changed CMake inputs were reused.' }
    [IO.File]::AppendAllText($cmakeCache, [Environment]::NewLine + 'CMAKE_SUPPRESS_REGENERATION:BOOL=ON' + [Environment]::NewLine)
    if (Test-MhCmakeReuse $cmake $fixture 'runtime' $fingerprint 'sdk' $srcDir) { throw 'Disabled CMake regeneration was reused.' }
    $existing = Join-Path $fixture 'existing.exe'
    [IO.File]::WriteAllText($existing, 'do not overwrite')
    $before = Get-MhSha256 $existing
    $rejected = $false
    try { & (Join-Path $repo 'tools/mh.ps1') deliver -ClientDir $fixture -DeliverName 'existing.exe' -LocalBuild } catch { $rejected = $_.Exception.Message -like 'Refusing to overwrite*' }
    if (!$rejected -or (Get-MhSha256 $existing) -cne $before) { throw 'Existing delivery was not safely rejected.' }
    $envState = Import-MhDevEnv -CacheDirectory $fixture
    $oldPath = $env:Path
    if ((Import-MhDevEnv -CacheDirectory $fixture).Cache -ne 'hit' -or $oldPath -cne $env:Path) { throw 'Warm environment cache changed PATH.' }
    $originalHome = $env:JAVA_HOME
    $pathRejected = $false
    try {
        $env:JAVA_HOME = Join-Path $fixture 'missing-java'
        try { Import-MhDevEnv -CacheDirectory $fixture | Out-Null } catch { $pathRejected = $_.Exception.Message -like 'Missing tool:*' }
    } finally { $env:JAVA_HOME = $originalHome }
    if (!$pathRejected) { throw 'Changed JAVA_HOME incorrectly reused the cache.' }
    $cachePath = $envState.CachePath
    $savedCache = [IO.File]::ReadAllText($cachePath)
    try {
        $envData = $savedCache | ConvertFrom-Json -AsHashtable
        $envData.key.java_ticks = [long]$envData.key.java_ticks - 1
        [IO.File]::WriteAllText($cachePath, ($envData | ConvertTo-Json -Depth 6))
        if ((Import-MhDevEnv -CacheDirectory $fixture).Cache -ne 'rebuilt') { throw 'Changed tool timestamp did not invalidate the cache.' }
    } finally { [IO.File]::WriteAllText($cachePath, $savedCache) }
    if (!(Get-Command Invoke-MhHostTests -ErrorAction SilentlyContinue)) { throw 'Invoke-MhHostTests missing.' }
    $deliverText = [IO.File]::ReadAllText((Join-Path $repo 'tools/mh/deliver.ps1'))
    if ($deliverText -notmatch 'Sort-Object LastWriteTimeUtc -Descending') { throw 'Deliver does not auto-select newest runtime.' }
    if ($deliverText -notmatch 'Invoke-MhHostTests') { throw 'Deliver does not gate on Invoke-MhHostTests.' }
    if ($deliverText -notmatch 'molehero-\$\(\$Commit\.Substring\(0, 8\)') { throw 'Deliver default naming missing.' }
    $gcClient = Join-Path $fixture 'gc-client'
    [void][IO.Directory]::CreateDirectory($gcClient)
    foreach ($n in @('molehero-feat-r13-20261209.exe', 'molehero-feat-r14-20261209.exe', 'molehero-opt-r6-20261208.exe')) { [IO.File]::WriteAllText((Join-Path $gcClient $n), 'x') }
    [IO.File]::SetLastWriteTimeUtc((Join-Path $gcClient 'molehero-feat-r14-20261209.exe'), [DateTime]::UtcNow)
    [IO.File]::SetLastWriteTimeUtc((Join-Path $gcClient 'molehero-feat-r13-20261209.exe'), [DateTime]::UtcNow.AddDays(-1))
    [IO.File]::SetLastWriteTimeUtc((Join-Path $gcClient 'molehero-opt-r6-20261208.exe'), [DateTime]::UtcNow.AddDays(-2))
    $gcPlan = @(Get-MhGcPlan -ClientDir $gcClient -MoleHeroRoot (Join-Path $fixture 'no-such-root') -TempDir (Join-Path $fixture 'no-such-temp') -KeepExes 1)
    $feat14 = $gcPlan | Where-Object { $_.Path -like '*molehero-feat-r14*' }
    $feat13 = $gcPlan | Where-Object { $_.Path -like '*molehero-feat-r13*' }
    if (!$feat14 -or $feat14.Action -ne 'Keep' -or !$feat13 -or $feat13.Action -ne 'Delete') { throw 'Gc feat exe rotation classification wrong.' }
    if (!(Test-MhGcProtected -Path (Join-Path $fixture 'saves/x')) -or !(Test-MhGcProtected -Path (Join-Path $fixture 'SharedObjects/x'))) { throw 'Gc protected segments not refused.' }
    if (Test-MhGcProtected -Path (Join-Path $repo '%SystemDrive%')) { throw 'Gc literal %SystemDrive% must be plannable.' }
    Write-Output 'Workflow reuse, environment and delivery tests passed.'

} finally { if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force } }

# --- Round 6 tooling: report parsing, gc red lines, changed routing ---
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
Import-Module (Join-Path $repo 'tools/mh.psm1') -Force
$sandbox = Join-Path $env:TEMP ('mh-gc-test-' + [guid]::NewGuid().ToString('N'))
$client = Join-Path $sandbox 'Client'
$app = Join-Path $sandbox 'App'
$temp = Join-Path $sandbox 'Temp'
New-Item -ItemType Directory -Force -Path $client, (Join-Path $app 'saves'), (Join-Path $app 'SharedObjects'), (Join-Path $app 'CustomUI'), (Join-Path $temp 'ruffle-pool-TEST') | Out-Null
try {
    Set-Content -LiteralPath (Join-Path $client 'Client.exe') -Value 'keep'
    Set-Content -LiteralPath (Join-Path $client 'molehero-notes.txt') -Value 'keep'
    $ages = @{ r1 = 3; r2 = 1; r3 = 2 }
    foreach ($tag in 'r1', 'r2', 'r3') {
        $exePath = Join-Path $client ('molehero-opt-' + $tag + '-20261208.exe')
        Set-Content -LiteralPath $exePath -Value 'x'
        (Get-Item -LiteralPath $exePath).LastWriteTime = (Get-Date).AddHours(-1 * $ages[$tag])
    }
    $plan = @(Get-MhGcPlan -ClientDir $client -MoleHeroRoot $app -TempDir $temp -KeepExes 1 -PinExe 'molehero-opt-r3-20261208.exe')
    $deletes = @($plan | Where-Object { $_.Action -eq 'Delete' })
    $exeDeletes = @($deletes | Where-Object { $_.Kind -eq 'Exe' })
    if ($exeDeletes.Count -ne 1) { throw ('gc planned ' + $exeDeletes.Count + ' EXE deletes, expected 1.') }
    if ($exeDeletes[0].Path -notmatch 'molehero-opt-r1-') { throw 'gc kept the wrong verification EXE.' }
    $kept = @($plan | Where-Object { $_.Action -eq 'Keep' } | ForEach-Object { Split-Path -Leaf $_.Path })
    if ('molehero-opt-r3-20261208.exe' -notin $kept) { throw 'gc did not pin the requested EXE.' }
    if ('molehero-opt-r2-20261208.exe' -notin $kept) { throw 'gc did not keep the newest EXE.' }
    if (@($plan | Where-Object { $_.Path -like '*Client.exe' -or $_.Path -like '*molehero-notes.txt' }).Count) { throw 'gc planned a non-verification file.' }
    if (!(Test-MhGcProtected (Join-Path $temp 'ruffle-pool-TEST') $temp)) { throw 'gc did not protect ruffle-pool-*.' }
    if (!(Test-MhGcProtected (Join-Path $app 'saves/a.sol') $temp)) { throw 'gc did not protect saves.' }
    if (!(Test-MhGcProtected (Join-Path $app 'SharedObjects/a.sol') $temp)) { throw 'gc did not protect SharedObjects.' }
    if (Test-MhGcProtected (Join-Path $client 'molehero-opt-r1-20261208.exe') $temp) { throw 'gc over-protected a normal file.' }

    $mapped = @(Get-MhChangedTestGroups -Paths @('core/src/player.rs', 'render/wgpu/src/lib.rs', 'desktop/src/main.rs', 'tools/mh.ps1'))
    foreach ($group in 'Core', 'Audio', 'Wgpu', 'Desktop', 'Scripts') { if ($group -notin $mapped) { throw ('changed routing missed ' + $group) } }
    if (@(Get-MhChangedTestGroups -Paths @('docs/README.md')).Count) { throw 'changed routing mapped a docs-only change.' }

    $fake = Join-Path $sandbox 'LocalAppData'
    $logDir = Join-Path $fake 'MoleHeroRuffle/Desktop/cache/log'
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
    $sha = 'a' * 64
    $hostLines = @(
        ('[2026-12-08 23:32:24] runtime-sha256=' + $sha + ' host=D:\sandbox\h.exe'),
        ('[2026-12-08 23:33:35] runtime-sha256=' + $sha + ' host=D:\sandbox\h.exe exit-code-dec=0 exit-code=0x0')
    )
    [IO.File]::WriteAllLines((Join-Path $logDir 'host.log'), $hostLines, [Text.Encoding]::Unicode)
    $logLines = @()
    foreach ($i in 0..3) {
        $logLines += ('2026-12-08T15:32:3' + $i + '.000000Z  INFO ruffle_core::player: frame diagnostics: CPU player_id=1 stage="render_total" n=100 mean_ms=4.000 p95_ms=5.000 min_ms=1.000 max_ms=9.000 discarded=0 p99_ms=6.000')
        $logLines += ('2026-12-08T15:32:3' + $i + '.100000Z  INFO ruffle_core::player: frame diagnostics: CPU player_id=1 stage="avm2_frame" n=100 mean_ms=2.000 p95_ms=3.000 min_ms=1.000 max_ms=7.000 discarded=0 p99_ms=4.000')
    }
    $logLines += '2026-12-08T15:32:31.000000Z  INFO ruffle_core::player: Memory stats: proc_private_mib=2000.0 proc_ws_mib=1500.0 shape_cpu_bytes=100 gc_objects=10 active_shape_bytes=5 bitmap_cpu_bytes=6'
    $logLines += '2026-12-08T15:33:30.000000Z  INFO ruffle_core::player: Memory stats: proc_private_mib=2060.0 proc_ws_mib=1520.0 shape_cpu_bytes=200 gc_objects=20 active_shape_bytes=6 bitmap_cpu_bytes=7'
    $logLines += '2026-12-08T15:33:00.000000Z  INFO ruffle_core::player: Private VM breakdown: priv=2000.0MiB(regs=100) mapped=10.0MiB img=5.0MiB [<1M=1 1-16M=2 16-64M=3 >=64M=4 top=64.0MiB]'
    $logLines += '2026-12-08T15:33:10.000000Z  WARN ruffle_core::player: Slow frame: total=120.0ms update=100.0ms render=20.0ms frames=1 player_id=1 seq=1 ticks=1 upd(preload=0.0 avm2=5.0 act=0.0 pick=1.0 gc=0.5/2 maint=0.0 sock=0.0 net=0.0 wrk=0.0 tmr=0.0 strm=0.0 aud=0.0) rnd(ev=0.0 rec=1.0 font=0.0 draw=2.0 sub=1.0 pool=1.0 poll=0.0 tex=3 up_kib=4 tb=1 te=0 eh=0 tp=1 eo=0 ub=2 uu=0 ug=1) transient_kib=10'
    $logLines += '2026-12-08T15:33:20.000000Z  INFO ruffle_core::player: AVM2 hotspots: player_id=1 AVM2 hotspots (Function::exec and direct native calls; current thread; microseconds):'
    $logLines += '123 utils::DllLoader$/doDec() calls=4 inclusive_us=5000 self_us=4900'
    [IO.File]::WriteAllLines((Join-Path $logDir 'ruffle.log'), $logLines, [Text.UTF8Encoding]::new($false))

    $previousLocalAppData = $env:LOCALAPPDATA
    $env:LOCALAPPDATA = $fake
    try {
        $report = Invoke-MhReport -AsJson | ConvertFrom-Json
        if ([math]::Abs($report.duration_seconds - 71) -gt 1) { throw ('report duration wrong: ' + $report.duration_seconds) }
        if ($report.stages_full.render_total.mean_ms -ne 4) { throw ('report render_total wrong: ' + $report.stages_full.render_total.mean_ms) }
        if ($report.slow_totals.total.sum -ne 120) { throw ('report slow total wrong: ' + $report.slow_totals.total.sum) }
        if ($report.memory.slope_mib_per_s -le 0) { throw 'report memory slope not positive.' }
        if (@($report.hotspots)[0].name -ne 'utils::DllLoader$/doDec()') { throw 'report hotspot aggregation wrong.' }
        if ($report.private_vm -notmatch '>=64M=4') { throw 'report private vm not captured.' }
        $baselinePath = Join-Path $sandbox 'baseline.json'
        Invoke-MhReport -SaveBaseline $baselinePath | Out-Null
        if (!(Test-Path -LiteralPath $baselinePath)) { throw 'report did not save a baseline.' }
        if ((Invoke-MhReport -CompareBaseline $baselinePath | Out-String) -notmatch 'render_total') { throw 'report compare did not emit a stage table.' }
        if ((Get-Command Invoke-MhGc).Parameters['KeepExes'].Aliases -notcontains 'Keep') { throw 'gc is missing the -Keep alias.' }
    } finally { $env:LOCALAPPDATA = $previousLocalAppData }
} finally {
    Remove-Item -LiteralPath $sandbox -Recurse -Force -ErrorAction SilentlyContinue
}
Write-Output 'Tooling report/gc/changed tests passed.'

# --- Toolchain upgrade: logs R8/R9 fields, report -Last/-Timeline, handoff, routing ---
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
Import-Module (Join-Path $repo 'tools/mh.psm1') -Force
$sandbox2 = Join-Path $env:TEMP ('mh-upgrade-test-' + [guid]::NewGuid().ToString('N'))
$fake2 = Join-Path $sandbox2 'LocalAppData'
$logDir2 = Join-Path $fake2 'MoleHeroRuffle/Desktop/cache/log'
New-Item -ItemType Directory -Force -Path $logDir2 | Out-Null
$previousLocalAppData2 = $env:LOCALAPPDATA
try {
    $sha2 = 'c' * 64
    $host2 = @(
        ('[2026-12-07 23:00:00] runtime-sha256=' + $sha2 + ' host=D:\sandbox2\h.exe'),
        ('[2026-12-07 23:01:00] runtime-sha256=' + $sha2 + ' host=D:\sandbox2\h.exe exit-code-dec=0 exit-code=0x0'),
        ('[2026-12-07 23:02:00] runtime-sha256=' + $sha2 + ' host=D:\sandbox2\h.exe'),
        ('[2026-12-07 23:03:00] runtime-sha256=' + $sha2 + ' host=D:\sandbox2\h.exe exit-code-dec=0 exit-code=0x0')
    )
    [IO.File]::WriteAllLines((Join-Path $logDir2 'host.log'), $host2, [Text.Encoding]::Unicode)
    $diagSessions = @(
        @{ times = @('2026-12-07T15:00:05.000000Z', '2026-12-07T15:00:15.000000Z', '2026-12-07T15:00:25.000000Z'); render_total = @(10, 12, 14); render_record = @(4, 5, 6); wgpu_submit = @(1, 2, 3); avm2_frame = @(2, 3, 4); gc_step = @(0.5, 0.6, 0.7) },
        @{ times = @('2026-12-07T15:02:05.000000Z', '2026-12-07T15:02:15.000000Z'); render_total = @(20, 22); render_record = @(8, 9); wgpu_submit = @(2, 3); avm2_frame = @(4, 5); gc_step = @(0.8, 0.9) }
    )
    $log2 = @()
    foreach ($ds in $diagSessions) {
        for ($wi = 0; $wi -lt $ds.times.Count; $wi++) {
            foreach ($stage in 'render_total', 'render_record', 'wgpu_submit', 'avm2_frame', 'gc_step') {
                $mean = [double]$ds[$stage][$wi]
                $stageOffsets = @{ render_total = '000000'; render_record = '003000'; wgpu_submit = '006000'; avm2_frame = '001000'; gc_step = '002000' }
                $stageTs = $ds.times[$wi] -replace '\.000000Z$', ('.' + $stageOffsets[$stage] + 'Z')
                $log2 += ('{0}  INFO ruffle_core::player: frame diagnostics: CPU player_id=1 stage="{1}" n=100 mean_ms={2} p95_ms={3} min_ms=1.000 max_ms={4} discarded=0 p99_ms={5}' -f $stageTs, $stage, $mean, ($mean + 2), ($mean + 10), ($mean + 4))
            }
        }
    }
    $log2 += '2026-12-07T15:00:10Z INFO x: Memory stats: proc_private_mib=100.0 proc_ws_mib=50.0 shape_cpu_bytes=1000 gc_debt=1 evicted_shapes=1 evicted_bitmaps=1 evicted_caches=1 evict_scans=1 evict_rej_shared=0 gc_objects=10 movies=1'
    $log2 += '2026-12-07T15:00:20Z WARN x: Slow frame: total=120.0ms update=100.0ms render=20.0ms frames=1 player_id=1 seq=1'
    $log2 += '2026-12-07T15:00:30Z INFO x: GPU live: bmp=5(log=0.5MiB/64k=1.0MiB) empty=10(log=1.0MiB/64k=2.0MiB) pool=2(log=2.0MiB/al=2.5MiB) pb_tex=0(0.0MiB) mesh_buf=1(0.5MiB) other_buf=1(0.5MiB) total_log=4.5MiB total_al=5.0MiB pool_idle_mib=3.0 pool_active_mib=0.5 deferred_tex_count=1 deferred_tex_mib=0.1 deferred_buf_count=1 deferred_buf_mib=0.1 empty_pool=2(0.4MiB)'
    $log2 += '2026-12-07T15:00:40Z INFO x: Private VM breakdown: priv=100.0MiB(regs=40) mapped=8.0MiB img=4.0MiB [<1M=1.0 1-16M=2.0 16-64M=3.0 >=64M=4.0 top=32.0MiB] large_regs=5 huge_regs=1 top8=[32,16]'
    $log2 += '2026-12-07T15:00:50Z INFO x: Memory stats: proc_private_mib=110.0 proc_ws_mib=55.0 shape_cpu_bytes=2000 gc_debt=2 evicted_shapes=2 evicted_bitmaps=2 evicted_caches=2 evict_scans=2 evict_rej_shared=1 gc_objects=20 movies=2'
    $log2 += '2026-12-07T15:02:01Z INFO wgpu_core::instance: Using preferred backend: DX12'
    $log2 += '2026-12-07T15:02:01Z INFO wgpu_core::instance: Using fallback backend: GL'
    $log2 += '2026-12-07T15:02:02Z INFO wgpu_hal::dx12::adapter: Using graphics API: Vulkan'
    $log2 += '2026-12-07T15:02:02Z INFO wgpu_core::instance: Using surface format: Bgra8UnormSrgb'
    $log2 += '2026-12-07T15:02:10Z INFO x: Memory stats: proc_private_mib=200.0 proc_ws_mib=80.0 shape_cpu_bytes=5000 gc_debt=5 evicted_shapes=10 evicted_bitmaps=20 evicted_cpu_bitmaps=3 evicted_caches=3 evict_scans=100 evict_rej_shared=40 evict_rej_unloaded=2 gc_objects=10 movies=1'
    $log2 += '2026-12-07T15:02:12Z INFO x: GPU live: bmp=10(log=1.0MiB/64k=2.0MiB) empty=20(log=3.0MiB/64k=4.0MiB) pool=5(log=5.0MiB/al=6.0MiB) pb_tex=1(0.5MiB) mesh_buf=2(1.5MiB) other_buf=3(2.5MiB) total_log=15.5MiB total_al=17.5MiB pool_idle_mib=7.0 pool_active_mib=1.0 deferred_tex_count=4 deferred_tex_mib=0.7 deferred_buf_count=2 deferred_buf_mib=0.3 empty_pool=6(1.2MiB)'
    $log2 += '2026-12-07T15:02:14Z INFO x: Private VM breakdown: priv=200.0MiB(regs=50) mapped=10.0MiB img=5.0MiB [<1M=1.0 1-16M=2.0 16-64M=3.0 >=64M=4.0 top=64.0MiB] large_regs=7 huge_regs=1 top8=[64,32,16]'
    $log2 += '2026-12-07T15:02:30Z WARN x: Slow frame: total=130.0ms update=110.0ms render=20.0ms frames=1 player_id=1 seq=2'
    $log2 += '2026-12-07T15:02:50Z INFO x: Memory stats: proc_private_mib=260.0 proc_ws_mib=95.0 shape_cpu_bytes=8000 gc_debt=9 evicted_shapes=14 evicted_bitmaps=26 evicted_cpu_bitmaps=6 evicted_caches=8 evict_scans=115 evict_rej_shared=47 evict_rej_unloaded=5 gc_objects=30 movies=3'
    $log2 += '2026-12-07T15:02:55Z INFO x: GPU live: bmp=12(log=1.5MiB/64k=2.5MiB) empty=30(log=4.0MiB/64k=5.0MiB) pool=6(log=6.0MiB/al=7.0MiB) pb_tex=2(1.0MiB) mesh_buf=3(2.0MiB) other_buf=4(3.0MiB) total_log=20.5MiB total_al=22.5MiB pool_idle_mib=9.5 pool_active_mib=2.0 deferred_tex_count=8 deferred_tex_mib=1.4 deferred_buf_count=3 deferred_buf_mib=0.6 empty_pool=9(1.8MiB)'
    $log2 += '2026-12-07T15:02:57Z INFO x: Private VM breakdown: priv=260.0MiB(regs=60) mapped=12.0MiB img=6.0MiB [<1M=2.5 1-16M=4.0 16-64M=9.0 >=64M=20.0 top=64.0MiB] large_regs=11 huge_regs=2 top8=[64,48,32,16]'
    [IO.File]::WriteAllLines((Join-Path $logDir2 'ruffle.log'), $log2, [Text.UTF8Encoding]::new($false))
    $env:LOCALAPPDATA = $fake2
    $tool2 = Join-Path $repo 'tools/mh.ps1'
    $lres = @(& $tool2 logs -Session 1 -Json | ConvertFrom-Json)[0]
    if ($lres.graphics_backend.preferred -cne 'DX12' -or $lres.graphics_backend.fallback -cne 'GL' -or $lres.graphics_backend.api -cne 'Vulkan' -or $lres.graphics_backend.surface_format -cne 'Bgra8UnormSrgb') { throw 'graphics backend parsing wrong.' }
    if (@($lres.gpu_live).Count -ne 2) { throw 'gpu_live count wrong.' }
    $gpuLast2 = @($lres.gpu_live)[1]
    if ($gpuLast2.empty -ne 30 -or $gpuLast2.empty_pool -ne 9 -or $gpuLast2.pool_idle -ne 9.5 -or $gpuLast2.pool_active -ne 2 -or $gpuLast2.deferred_tex -ne 8 -or $gpuLast2.total_al -ne 22.5 -or $gpuLast2.mesh_buf_mib -ne 2) { throw 'gpu_live parsing wrong.' }
    if (@($lres.private_vm).Count -ne 2) { throw 'private_vm count wrong.' }
    $vmLast2 = @($lres.private_vm)[1]
    if ($vmLast2.priv_mib -ne 260 -or $vmLast2.regs -ne 60 -or $vmLast2.lt1m -ne 2.5 -or $vmLast2.b1_16m -ne 4 -or $vmLast2.b16_64m -ne 9 -or $vmLast2.ge64m -ne 20 -or $vmLast2.top_mib -ne 64 -or $vmLast2.large_regs -ne 11 -or $vmLast2.huge_regs -ne 2) { throw 'private_vm parsing wrong.' }
    if (@($vmLast2.top8).Count -ne 4 -or @($vmLast2.top8)[1] -ne 48) { throw 'private_vm top8 wrong.' }
    if ($lres.memory_delta.gc_debt -ne 4 -or $lres.memory_delta.evicted_caches -ne 5 -or $lres.memory_delta.evict_scans -ne 15 -or $lres.memory_delta.evict_rej_shared -ne 7 -or $lres.memory_delta.evicted_shapes -ne 4) { throw 'new memory_delta fields wrong.' }
    $logsText = (& $tool2 logs -Session 1) -join "`n"
    if ($logsText -notmatch 'graphics_backend:' -or $logsText -notmatch 'gpu_live:' -or $logsText -notmatch 'private_vm:') { throw 'logs text missing new sections.' }
    $lastText = (& $tool2 report -Last 2) -join "`n"
    if ($lastText -notmatch 'report -Last 2' -or $lastText -notmatch 'render_total=') { throw 'report -Last text wrong.' }
    $lastRows = @(@(& $tool2 report -Last 2 -Json | ConvertFrom-Json))
    if ($lastRows.Count -ne 2) { throw ('report -Last count wrong: ' + $lastRows.Count) }
    $row2 = $lastRows[1]
    if ($row2.runtime_sha256_short -cne 'cccccccc' -or $row2.private_last_mib -ne 260 -or $row2.gpu_total_al_mib -ne 22.5 -or $row2.lt1m_mib -ne 2.5 -or $row2.b16_64m_mib -ne 9 -or $row2.evict_scans -ne 115 -or $row2.evicted_caches -ne 8 -or $row2.evicted_shapes -ne 14 -or $row2.render_total_mean_ms -ne 22) { throw 'report -Last row wrong.' }
    $tlText = (& $tool2 report -Session 2 -Timeline) -join "`n"
    if ($tlText -notmatch 'timeline:' -or $tlText -notmatch 'residual') { throw 'report timeline text wrong.' }
    $tlJson = @(& $tool2 report -Session 2 -Timeline -Json | ConvertFrom-Json)[0]
    if (@($tlJson.timeline).Count -ne 3) { throw ('timeline count wrong: ' + @($tlJson.timeline).Count) }
    $tl0 = @($tlJson.timeline)[0]
    if ($tl0.render_total -ne 10 -or $tl0.render_record -ne 4 -or $tl0.wgpu_submit -ne 1 -or $tl0.residual -ne 5) { throw 'timeline residual wrong.' }
    $rep = @(& $tool2 report -Session 1 -Json | ConvertFrom-Json)[0]
    if ($rep.graphics_backend.api -cne 'Vulkan' -or $rep.gpu_live_last.total_al -ne 22.5 -or $rep.private_vm_last.large_regs -ne 11 -or $rep.memory.gc_debt -ne 9 -or $rep.memory.evicted_caches -ne 8) { throw 'report single-session new fields wrong.' }
    $repText = (& $tool2 report -Session 1) -join "`n"
    if ($repText -notmatch 'graphics backend:' -or $repText -notmatch 'gpu live:' -or $repText -notmatch 'private vm structured:' -or $repText -notmatch 'gc/evict:') { throw 'report text missing new sections.' }
    $hj = @(& $tool2 handoff -Json | ConvertFrom-Json)[0]
    if (-not $hj.branch) { throw 'handoff branch missing.' }
    if (@($hj.handoff_points).Count -gt 10) { throw 'handoff points exceed 10.' }
    if (-not $hj.latest_session -or $hj.latest_session.runtime_sha256_short -cne 'cccccccccccc' -or $hj.latest_session.private_last_mib -ne 260) { throw 'handoff latest session wrong.' }
    $hLines = @(& $tool2 handoff)
    if ($hLines.Count -gt 35) { throw ('handoff text too long: ' + $hLines.Count) }
    $hText = $hLines -join "`n"
    if ($hText -match 'SECRET' -or $hText -notmatch 'branch=') { throw 'handoff text wrong.' }
    $helpText2 = (& $tool2 help) -join "`n"
    if ($helpText2 -notmatch 'handoff' -or $helpText2 -notmatch 'report -Last 4') { throw 'help text wrong.' }
    $helpText3 = (& $tool2 -Help) -join "`n"
    if ($helpText3 -notmatch 'handoff') { throw '-Help routing wrong.' }
    if (!(Get-Command Invoke-MhTests).Parameters.ContainsKey('TouchChanged')) { throw 'test -TouchChanged param missing.' }
    if (!(Get-Command Invoke-MhReport).Parameters.ContainsKey('Last')) { throw 'report -Last param missing.' }
    if (!(Get-Command Invoke-MhReport).Parameters.ContainsKey('Timeline')) { throw 'report -Timeline param missing.' }
    if (!(Get-Command Get-MhHandoff -ErrorAction SilentlyContinue)) { throw 'Get-MhHandoff missing.' }
    if (!(Test-MhDocsOnlyChange -Paths @('docs/HANDOFF.md'))) { throw 'docs-only detection failed.' }
    if (!(Test-MhDocsOnlyChange -Paths @('docs/a.md', 'AGENTS.md'))) { throw 'docs+AGENTS detection failed.' }
    if (Test-MhDocsOnlyChange -Paths @('docs/a.md', 'core/src/lib.rs')) { throw 'mixed change misdetected as docs-only.' }
    if (Test-MhDocsOnlyChange -Paths @()) { throw 'empty change misdetected as docs-only.' }
    if (@(Get-MhChangedTestGroups -Paths @('docs/HANDOFF.md')).Count) { throw 'docs change mapped to a test group.' }
    Write-Output 'Toolchain upgrade tests passed.'
} finally {
    $env:LOCALAPPDATA = $previousLocalAppData2
    if (Test-Path -LiteralPath $sandbox2) { Remove-Item -LiteralPath $sandbox2 -Recurse -Force -ErrorAction SilentlyContinue }
}

# --- Regression: report -Last with 0-sample and 1-sample sessions (Count crash) ---
$sandbox3 = Join-Path $env:TEMP ('mh-last-count-test-' + [guid]::NewGuid().ToString('N'))
$fake3 = Join-Path $sandbox3 'LocalAppData'
$logDir3 = Join-Path $fake3 'MoleHeroRuffle/Desktop/cache/log'
New-Item -ItemType Directory -Force -Path $logDir3 | Out-Null
$previousLocalAppData3 = $env:LOCALAPPDATA
try {
    $sha3 = 'd' * 64
    $host3 = @(
        ('[2026-12-07 23:00:00] runtime-sha256=' + $sha3 + ' host=D:\sandbox3\h.exe'),
        ('[2026-12-07 23:01:00] runtime-sha256=' + $sha3 + ' host=D:\sandbox3\h.exe exit-code-dec=0 exit-code=0x00000000'),
        ('[2026-12-07 23:02:00] runtime-sha256=' + $sha3 + ' host=D:\sandbox3\h.exe'),
        ('[2026-12-07 23:03:00] runtime-sha256=' + $sha3 + ' host=D:\sandbox3\h.exe exit-code-dec=0 exit-code=0x00000000'),
        ('[2026-12-07 23:04:00] runtime-sha256=' + $sha3 + ' host=D:\sandbox3\h.exe'),
        ('[2026-12-07 23:05:00] runtime-sha256=' + $sha3 + ' host=D:\sandbox3\h.exe exit-code-dec=0 exit-code=0x00000000')
    )
    [IO.File]::WriteAllLines((Join-Path $logDir3 'host.log'), $host3, [Text.Encoding]::Unicode)
    $memLine = { param($ts, $priv) "$ts INFO x: Memory stats: proc_private_mib=$priv proc_ws_mib=50.0 shape_cpu_bytes=1000 gc_debt=1 evicted_shapes=1 evicted_bitmaps=1 evicted_caches=1 evict_scans=1 evict_rej_shared=0 gc_objects=10 movies=1" }
    $gpuLine = { param($ts) "$ts INFO x: GPU live: bmp=5(log=0.5MiB/64k=1.0MiB) empty=10(log=1.0MiB/64k=2.0MiB) pool=2(log=2.0MiB/al=2.5MiB) pb_tex=0(0.0MiB) mesh_buf=1(0.5MiB) other_buf=1(0.5MiB) total_log=4.5MiB total_al=5.0MiB pool_idle_mib=3.0 pool_active_mib=0.5 deferred_tex_count=1 deferred_tex_mib=0.1 deferred_buf_count=1 deferred_buf_mib=0.1 empty_pool=2(0.4MiB)" }
    $vmLine = { param($ts, $priv) "$ts INFO x: Private VM breakdown: priv=${priv}MiB(regs=40) mapped=8.0MiB img=4.0MiB [<1M=1.0 1-16M=2.0 16-64M=3.0 >=64M=4.0 top=32.0MiB] large_regs=5 huge_regs=1 top8=[32,16]" }
    $diag = { param($stem, $off, $stage, $mean) "$stem$off INFO ruffle_core::player: frame diagnostics: CPU player_id=1 stage=`"$stage`" n=100 mean_ms=$mean p95_ms=2.0 min_ms=1.000 max_ms=10.0 discarded=0 p99_ms=4.0" }
    $log3 = @(
        (& $diag '2026-12-07T15:00:05' '.000000Z' 'render_total' 10),
        '2026-12-07T15:00:20Z WARN x: Slow frame: total=120.0ms update=100.0ms render=20.0ms frames=1 player_id=1 seq=1',
        (& $memLine '2026-12-07T15:02:10Z' 200),
        (& $gpuLine '2026-12-07T15:02:12Z'),
        (& $vmLine '2026-12-07T15:02:14Z' 200),
        '2026-12-07T15:02:20Z WARN x: Slow frame: total=130.0ms update=110.0ms render=20.0ms frames=1 player_id=1 seq=2',
        (& $diag '2026-12-07T15:04:05' '.000000Z' 'render_total' 30),
        (& $diag '2026-12-07T15:04:05' '.003000Z' 'render_record' 8),
        (& $diag '2026-12-07T15:04:05' '.006000Z' 'wgpu_submit' 2),
        (& $memLine '2026-12-07T15:04:10Z' 300),
        (& $gpuLine '2026-12-07T15:04:12Z'),
        (& $vmLine '2026-12-07T15:04:14Z' 300),
        (& $memLine '2026-12-07T15:04:50Z' 320),
        (& $gpuLine '2026-12-07T15:04:52Z'),
        (& $vmLine '2026-12-07T15:04:54Z' 320)
    )
    [IO.File]::WriteAllLines((Join-Path $logDir3 'ruffle.log'), $log3, [Text.UTF8Encoding]::new($false))
    $env:LOCALAPPDATA = $fake3
    $tool3 = Join-Path $repo 'tools/mh.ps1'
    $last3Rows = @(@(& $tool3 report -Last 3 -Json | ConvertFrom-Json))
    if ($last3Rows.Count -ne 3) { throw ('report -Last 3 regression count wrong: ' + $last3Rows.Count) }
    if ($null -ne $last3Rows[0].private_first_mib -or $null -ne $last3Rows[0].gpu_total_al_mib -or $null -ne $last3Rows[0].lt1m_mib) { throw 'report -Last 0-sample row should be nulls.' }
    if ($last3Rows[1].private_first_mib -ne 200 -or $last3Rows[1].private_last_mib -ne 200 -or $last3Rows[1].gpu_total_al_mib -ne 5) { throw 'report -Last 1-sample row wrong.' }
    if ($last3Rows[2].private_last_mib -ne 320 -or $last3Rows[2].gpu_total_al_mib -ne 5) { throw 'report -Last 2-sample row wrong.' }
    $last3Text = (& $tool3 report -Last 3 -Timeline) -join "`n"
    if ($last3Text -notmatch 'report -Last 3' -or $last3Text -notmatch 'timeline:') { throw 'report -Last 3 -Timeline did not emit latest timeline.' }
    Write-Output 'report -Last 0/1-sample regression tests passed.'
} finally {
    $env:LOCALAPPDATA = $previousLocalAppData3
    if (Test-Path -LiteralPath $sandbox3) { Remove-Item -LiteralPath $sandbox3 -Recurse -Force -ErrorAction SilentlyContinue }
}

# --- Regression: deliver RC freshness covers all 6 embedded inputs ---
$deliverText = [IO.File]::ReadAllText((Join-Path $repo 'tools/mh/deliver.ps1'))
foreach ($needle in @("Join-Path `$repo 'launcher/client/ui/index.html'", '$rtExe', "Join-Path `$repo 'launcher/client/RUFFLE-LICENSE.md'", "Join-Path `$repo 'launcher/client/assets/molehero.ico'", "Join-Path `$wv2Sdk 'LICENSE.txt'", "Join-Path `$wv2Sdk 'NOTICE.txt'")) {
    if (!$deliverText.Contains($needle)) { throw ('deliver RC freshness missing embedded input: ' + $needle) }
}
if ($deliverText -notmatch 'RC_TOUCHED=1') { throw 'deliver RC touch marker missing.' }
Write-Output 'deliver RC freshness 6-input coverage tests passed.'


