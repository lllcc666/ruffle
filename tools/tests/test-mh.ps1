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

