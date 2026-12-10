#Requires -Version 7.0
# MoleHero tooling: deliver layer. Dot-sourced by tools/mh.psm1; do not import directly.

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
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$rtRoot = Join-Path $repo 'runtime/native'

if ($Profile -and !$LocalBuild) { throw '-Profile requires -LocalBuild.' }
if (!$DeliverName -and $LocalBuild) {
    $head = (& git.exe -C $repo rev-parse --verify HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $head -notmatch '^[0-9a-f]{40}$') { throw 'Cannot identify recipe commit.' }
    $DeliverName = "molehero-$($head.Substring(0, 8))-$(Get-Date -Format yyyyMMdd).exe"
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
    $dirs = @(Get-ChildItem -LiteralPath $rtRoot -Directory | Where-Object { $_.Name -match '^([0-9a-f]{40}|local-[0-9a-f]{7,40})$' } | Sort-Object LastWriteTimeUtc -Descending)
    if (!$dirs.Count) { throw "Specify -Commit, -RunId or -RuntimeDir (found 0 runtimes in $rtRoot)." }
    $RuntimeDir = $dirs[0].FullName
    Write-Host "Selected newest runtime directory ($($dirs.Count) candidate(s)): $RuntimeDir"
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

if (-not $DeliverName) { $DeliverName = "molehero-$($Commit.Substring(0, 8).ToLowerInvariant())-$(Get-Date -Format yyyyMMdd).exe" }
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
    Invoke-MhHostTests
}

$rtExe = Join-Path $RuntimeDir 'ruffle.exe'
if (-not (Test-Path -LiteralPath $rtExe -PathType Leaf)) { $rtExe = Join-Path $RuntimeDir 'ruffle-molehero-native-v0.8.0-win64.exe' }
$rtSha = (Get-FileHash -LiteralPath $rtExe -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "RuntimeDir=$RuntimeDir"; Write-Host "RuntimeSha256=$rtSha"
$buildName = 'desktop-de2bf33f'; $buildDir = Join-Path $repo "build/$buildName"
$wv2Sdk = (Resolve-Path (Join-Path $repo 'tools/dependencies/webview2-1.0.3595.46')).Path
$cmake = if (Get-Command cmake.exe -ErrorAction SilentlyContinue) { 'cmake.exe' } else {
    Join-Path (Get-MhVsInstallPath) 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
}
$rtSlash = $rtExe -replace '\\', '/'; $wv2Slash = $wv2Sdk -replace '\\', '/'
$sourceSlash = (Join-Path $repo 'launcher/client') -replace '\\', '/'
$configure = $Clean -or !(Test-MhCmakeReuse $buildDir $RuntimeDir $rtSlash $rtSha $wv2Slash $sourceSlash)
if ($configure) {
    & $cmake -S (Join-Path $repo 'launcher/client') -B $buildDir -G 'Visual Studio 17 2022' -A x64 "-DMOLEHERO_RUFFLE_EXE=$rtSlash" "-DMOLEHERO_RUFFLE_SHA=$rtSha" "-DMOLEHERO_WEBVIEW2_SDK=$wv2Slash"
    if ($LASTEXITCODE -ne 0) { throw 'cmake configure failed' }
} else { Write-Host 'CMAKE_CONFIGURE_REUSED=1' }
$rcPath = Join-Path $buildDir 'client_embedded.rc'
if (Test-Path -LiteralPath $rcPath -PathType Leaf) {
    $rcWriteTime = (Get-Item -LiteralPath $rcPath).LastWriteTimeUtc
    $rcStale = $configure
    if (!$rcStale) {
        foreach ($embeddedInput in @((Join-Path $repo 'launcher/client/ui/index.html'), $rtExe, (Join-Path $repo 'launcher/client/RUFFLE-LICENSE.md'), (Join-Path $repo 'launcher/client/assets/molehero.ico'), (Join-Path $wv2Sdk 'LICENSE.txt'), (Join-Path $wv2Sdk 'NOTICE.txt'))) {
            if ((Test-Path -LiteralPath $embeddedInput -PathType Leaf) -and (Get-Item -LiteralPath $embeddedInput).LastWriteTimeUtc -gt $rcWriteTime) { $rcStale = $true; break }
        }
    }
    if ($rcStale) { (Get-Item -LiteralPath $rcPath).LastWriteTimeUtc = [DateTime]::UtcNow; Write-Host 'RC_TOUCHED=1' }
}
$buildArgs = @('--build', $buildDir, '--config', 'Release', '--target', 'MoleHeroDesktop')
if ($Clean) { $buildArgs += '--clean-first' }
& $cmake @buildArgs
if ($LASTEXITCODE -ne 0) { throw 'cmake build failed' }

$builtExe = Join-Path $buildDir 'Release/MoleHeroDesktop.exe'
Test-MhEmbeddedResources -Exe $builtExe -RuntimeExe $rtExe -RuntimeSha256 $rtSha -RuntimeLicense (Join-Path $repo 'launcher/client/RUFFLE-LICENSE.md') -UiHtml (Join-Path $repo 'launcher/client/ui/index.html') -WebLicense (Join-Path $wv2Sdk 'LICENSE.txt') -WebNotice (Join-Path $wv2Sdk 'NOTICE.txt') -IconIco (Join-Path $repo 'launcher/client/assets/molehero.ico')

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

function Test-MhEmbeddedResources {
[CmdletBinding(PositionalBinding = $false)]
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$RuntimeExe, [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$RuntimeSha256, [Parameter(Mandatory)][string]$RuntimeLicense, [Parameter(Mandatory)][string]$UiHtml, [Parameter(Mandatory)][string]$WebLicense, [Parameter(Mandatory)][string]$WebNotice, [string]$IconIco)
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
    $iconInfo = $native::FindResourceW($module, [IntPtr]::new(1), [IntPtr]::new(14))
    if ($iconInfo -eq [IntPtr]::Zero) { throw 'RT_GROUP_ICON resource 1 (app icon) was not found.' }
    $iconSize = [int]$native::SizeofResource($module, $iconInfo)
    if ($iconSize -le 6) { throw 'RT_GROUP_ICON resource 1 (app icon) is malformed (too small).' }
    $iconPtr = $native::LockResource($native::LoadResource($module, $iconInfo))
    if ($iconPtr -eq [IntPtr]::Zero) { throw 'RT_GROUP_ICON resource 1 (app icon) could not be read.' }
    $groupBytes = [byte[]]::new($iconSize); [Runtime.InteropServices.Marshal]::Copy($iconPtr, $groupBytes, 0, $iconSize)
    $groupCount = [BitConverter]::ToUInt16($groupBytes, 4)
    if ($groupCount -eq 0 -or $iconSize -ne 6 + 14 * $groupCount) { throw "RT_GROUP_ICON resource 1 is malformed (size $iconSize, frames $groupCount)." }
    if (!$IconIco) { $IconIco = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../../launcher/client/assets/molehero.ico')) }
    if (!(Test-Path -LiteralPath $IconIco -PathType Leaf)) { throw "Source icon not found: $IconIco" }
    $icoBytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $IconIco).Path)
    if ($icoBytes.Length -lt 6) { throw "Source icon $IconIco is malformed (too small)." }
    $srcCount = [BitConverter]::ToUInt16($icoBytes, 4)
    if ($srcCount -ne $groupCount) { throw "RT_GROUP_ICON frame count $groupCount does not match source icon frame count $srcCount." }
    $iconFailed = 0
    for ($i = 0; $i -lt $groupCount; $i++) {
        $nId = [BitConverter]::ToUInt16($groupBytes, 6 + 14 * $i + 12)
        $srcEntry = 6 + 16 * $i
        $srcBytes = [BitConverter]::ToUInt32($icoBytes, $srcEntry + 8)
        $srcOffset = [BitConverter]::ToUInt32($icoBytes, $srcEntry + 12)
        if ($srcBytes -eq 0 -or $srcOffset + $srcBytes -gt $icoBytes.Length) { throw "Source icon frame $i is malformed (offset $srcOffset, bytes $srcBytes)." }
        $srcFrame = [byte[]]::new([int]$srcBytes); [Array]::Copy($icoBytes, [int]$srcOffset, $srcFrame, 0, [int]$srcBytes)
        $sourceFrameSha = [BitConverter]::ToString($sha.ComputeHash($srcFrame)).Replace('-', '').ToLowerInvariant()
        $frameInfo = $native::FindResourceW($module, [IntPtr]::new($nId), [IntPtr]::new(3))
        if ($frameInfo -eq [IntPtr]::Zero) { $iconFailed++; Write-Output "resource RT_ICON $nId (icon frame $i) MISSING"; continue }
        $frameSize = [int]$native::SizeofResource($module, $frameInfo)
        $framePtr = $native::LockResource($native::LoadResource($module, $frameInfo))
        if ($frameSize -le 0 -or $framePtr -eq [IntPtr]::Zero) { $iconFailed++; Write-Output "resource RT_ICON $nId (icon frame $i) unreadable"; continue }
        $frameBytes = [byte[]]::new($frameSize); [Runtime.InteropServices.Marshal]::Copy($framePtr, $frameBytes, 0, $frameSize)
        $embeddedFrameSha = [BitConverter]::ToString($sha.ComputeHash($frameBytes)).Replace('-', '').ToLowerInvariant()
        if ($embeddedFrameSha -ceq $sourceFrameSha) { Write-Output "resource RT_ICON $nId (icon frame $i) ok sha256=$embeddedFrameSha" }
        else { $iconFailed++; Write-Output "resource RT_ICON $nId (icon frame $i) MISMATCH embedded=$embeddedFrameSha source=$sourceFrameSha" }
    }
    if ($iconFailed -ne 0) { throw "$iconFailed icon frame(s) did not match the source icon." }
    Write-Output "resource RT_GROUP_ICON 1 (app icon) ok frames=$groupCount bytes=$iconSize"
    if ($failed -ne 0) { throw "$failed embedded resource(s) did not match their inputs." }
    Write-Output 'all embedded resources match their inputs'
} finally { $sha.Dispose(); [void]$native::FreeLibrary($module) }
}
