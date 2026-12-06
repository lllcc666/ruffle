# Compile only, on the authorized GitHub-hosted workflow. Do not start the result.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or
    $env:GITHUB_REPOSITORY -cne 'lllcc666/ruffle' -or $env:GITHUB_REF -cne 'refs/heads/molehero' -or
    $env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$') {
    throw 'Build is restricted to GitHub-hosted Windows x64 Actions on lllcc666/ruffle:refs/heads/molehero.'
}
if (-not $env:GITHUB_WORKSPACE -or -not $env:RUNNER_TEMP -or -not $env:GITHUB_STEP_SUMMARY) {
    throw 'GitHub Actions workspace, runner temp directory, or step-summary path is missing.'
}

$tag = 'v0.8.0'
$commit = 'cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$upstream = 'https://github.com/ruffle-rs/ruffle.git'
$target = 'x86_64-pc-windows-msvc'
$toolchain = "1.99.0-$target"
# This order is part of the recipe. Check and apply each patch on top of the preceding ones.
$requiredPatches = @(
    'docs/ruffle-avm2-cn-gb.patch'
    'docs/ruffle-blank-bitmap-upload.patch'
    'docs/ruffle-chat-device-font-fallback.patch'
    'docs/ruffle-dictionary-weak-keys.patch'
    'docs/ruffle-frame-budget.patch'
    'docs/ruffle-loader-stop-display-content.patch'
    'docs/ruffle-movieclip-label-cache.patch'
    'docs/ruffle-simsun-strikes.patch'
    'docs/ruffle-urlloader-semantics.patch'
    'docs/ruffle-native-host-child.patch'
    'docs/ruffle-offscreen-direct.patch'
    'docs/ruffle-offscreen-sample-count.patch'
    'docs/ruffle-texture-pool-reuse.patch'
    'docs/ruffle-device-font-cjk-fallback.patch'
    'docs/ruffle-bitmap-texture-recycle.patch'
    'docs/ruffle-device-font-style.patch'
    'docs/ruffle-runtime-log-append.patch'
    'docs/ruffle-frame-diagnostics.patch'
    'docs/ruffle-bitmap-readback-copy.patch'
    'docs/ruffle-blank-scan-fast.patch'
    'docs/ruffle-gpu-error-diagnostics.patch'
    'docs/ruffle-event-dispatch-compact.patch'
    'docs/ruffle-readback-pool-budget.patch'
    'docs/ruffle-event-dispatch-readonly.patch'
    'docs/ruffle-hardlight-transparent.patch'
    'docs/ruffle-current-label-allocation.patch'
    'docs/ruffle-offscreen-diagnostics.patch'
    'docs/ruffle-readback-diagnostics.patch'
)
$exeName = 'ruffle-molehero-native-v0.8.0-win64.exe'
$stage = Join-Path $env:RUNNER_TEMP 'molehero-ruffle-native-artifact'
$stageArtifact = $env:MOLEHERO_INSTALL_ARTIFACTS -ceq 'true'

function Invoke-Native([string]$Command, [string[]]$Arguments) {
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Command exited with code $LASTEXITCODE." }
}

function Read-GitValue([string]$Repository, [string[]]$Arguments) {
    $values = @(Invoke-Native 'git.exe' (@('-C', $Repository) + $Arguments))
    if ($values.Count -ne 1 -or [string]::IsNullOrWhiteSpace($values[0])) {
        throw "Expected a single value from git $($Arguments -join ' ')."
    }
    return $values[0].Trim()
}

function Assert-Amd64Pe([string]$Path) {
    # Inspect the output header as data; never launch the built application.
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.BaseStream.Length -lt 64 -or $reader.ReadUInt16() -ne 0x5A4D) {
            throw 'Desktop build did not produce an MZ executable.'
        }
        $reader.BaseStream.Position = 0x3C
        $offset = $reader.ReadInt32()
        if ($offset -lt 64 -or $offset -gt ($reader.BaseStream.Length - 6)) {
            throw 'Desktop executable has an invalid PE header offset.'
        }
        $reader.BaseStream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Desktop executable is not AMD64 PE.'
        }
    } finally { $reader.Dispose() }
}

$recipe = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$expectedRecipe = [IO.Path]::GetFullPath((Join-Path $env:GITHUB_WORKSPACE 'native-recipe'))
if ($recipe -ine $expectedRecipe -or
    [IO.Path]::GetFullPath((Read-GitValue $recipe @('rev-parse', '--show-toplevel'))) -ine $expectedRecipe -or
    (Read-GitValue $recipe @('rev-parse', '--verify', 'HEAD')) -cne $env:GITHUB_SHA) {
    throw 'The recipe is not running from the expected checkout at the triggering commit.'
}
if ($stageArtifact -and (Test-Path -LiteralPath $stage)) { throw "Artifact staging path already exists: $stage" }

$work = Join-Path $env:RUNNER_TEMP ('mrn-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($work)
try {
    $source = Join-Path $work 'src'
    $targetDir = Join-Path $work 'target'
    $tagRef = "refs/tags/$tag"
    Invoke-Native 'git.exe' @('init', '--initial-branch=build', $source)
    Invoke-Native 'git.exe' @('-C', $source, 'config', '--local', 'core.longpaths', 'true')
    Invoke-Native 'git.exe' @('-C', $source, 'fetch', '--depth=1', '--no-tags', $upstream, "${tagRef}:${tagRef}")
    $fetchedCommit = Read-GitValue $source @('rev-parse', '--verify', "$tagRef^{commit}")
    if ($fetchedCommit -cne $commit) { throw "Upstream $tag resolved to $fetchedCommit, expected $commit." }
    Invoke-Native 'git.exe' @('-C', $source, 'checkout', '--detach', $commit)
    if ((Read-GitValue $source @('rev-parse', '--verify', 'HEAD')) -cne $commit) {
        throw 'Unexpected checked-out upstream revision.'
    }
    $env:SOURCE_DATE_EPOCH = Read-GitValue $source @('show', '--no-patch', '--format=%ct', 'HEAD')

    $patchRecords = [Collections.Generic.List[string]]::new()
    $number = 0
    foreach ($relative in ($requiredPatches)) {
        $number++
        $entry = @(Invoke-Native 'git.exe' @('-C', $recipe, 'ls-tree', 'HEAD', '--', $relative))
        if ($entry.Count -ne 1 -or $entry[0] -cnotmatch '^100(?:644|755) blob ([a-f0-9]{40})\t') {
            throw "Expected a regular tracked patch: $relative"
        }
        $patchBlob = $Matches[1]
        $patch = Join-Path $recipe $relative
        if (-not (Test-Path -LiteralPath $patch -PathType Leaf) -or
            (Read-GitValue $recipe @('hash-object', '--no-filters', '--', $patch)) -cne $patchBlob) {
            throw "Checked-out bytes do not match the recipe commit: $relative"
        }
        Invoke-Native 'git.exe' @('-C', $source, 'apply', '--index', '--check', '--', $patch)
        Invoke-Native 'git.exe' @('-C', $source, 'apply', '--index', '--', $patch)
        $patchSha = (Get-FileHash -LiteralPath $patch -Algorithm SHA256).Hash.ToLowerInvariant()
        $patchRecords.Add("patch-$number=$relative sha256=$patchSha")
    }
    $patchedTree = Read-GitValue $source @('write-tree')
    $lockSha = (Get-FileHash -LiteralPath (Join-Path $source 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()

    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = @(Invoke-Native $vswhere @('-latest', '-products', '*', '-version', '[17.1,18.0)',
        '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath'))
    if ($vs.Count -ne 1 -or -not $vs[0]) { throw 'Visual Studio 2022 x64 C++ tools were not found.' }
    & (Join-Path $vs[0] 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
    if ($env:VSCMD_ARG_HOST_ARCH -notin @('x64', 'amd64') -or $env:VSCMD_ARG_TGT_ARCH -notin @('x64', 'amd64') -or
        -not $env:VCToolsInstallDir -or -not $env:VCToolsVersion -or -not $env:WindowsSdkDir -or
        -not $env:WindowsSDKVersion -or -not $env:LIB -or -not $env:INCLUDE) {
        throw 'Visual Studio did not initialize an x64 host/x64 target MSVC and Windows SDK environment.'
    }
    $msvcBin = Join-Path $env:VCToolsInstallDir 'bin\Hostx64\x64'
    $sdkVersion = $env:WindowsSDKVersion -replace '[\\/]+$', ''
    # Get-Command can return several applications with the same name; the first
    # follows PATH resolution. Normalize equivalent Windows path spellings.
    $cl = [IO.Path]::GetFullPath((Get-Command cl.exe -CommandType Application | Select-Object -First 1).Path)
    $link = [IO.Path]::GetFullPath((Get-Command link.exe -CommandType Application | Select-Object -First 1).Path)
    $rc = [IO.Path]::GetFullPath((Get-Command rc.exe -CommandType Application | Select-Object -First 1).Path)
    $expectedCl = [IO.Path]::GetFullPath((Join-Path $msvcBin 'cl.exe'))
    $expectedLink = [IO.Path]::GetFullPath((Join-Path $msvcBin 'link.exe'))
    $expectedRc = [IO.Path]::GetFullPath((Join-Path $env:WindowsSdkDir "bin\$sdkVersion\x64\rc.exe"))
    if ($cl -ine $expectedCl -or $link -ine $expectedLink -or $rc -ine $expectedRc) {
        throw ("Compiler, linker, or resource compiler resolves outside the selected x64 toolchain.`n" +
            "cl.exe: actual=[$cl] expected=[$expectedCl]`n" +
            "link.exe: actual=[$link] expected=[$expectedLink]`n" +
            "rc.exe: actual=[$rc] expected=[$expectedRc]")
    }
    Invoke-Native 'rustup.exe' @('toolchain', 'install', $toolchain, '--profile', 'minimal')

    Push-Location -LiteralPath $source
    try {
        Invoke-Native 'rustup.exe' @('run', $toolchain, 'cargo', 'build', '--locked', '--release',
            '--manifest-path', (Join-Path $source 'Cargo.toml'), '--package', 'ruffle_desktop', '--bin', 'ruffle_desktop',
            '--target', $target, '--target-dir', $targetDir)
    } finally { Pop-Location }

    $exe = Join-Path $targetDir "$target\release\ruffle_desktop.exe"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Expected desktop executable missing: $exe" }
    Assert-Amd64Pe $exe
    $exeSha = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    $provenance = @(
        "recipe=$env:GITHUB_REPOSITORY@$env:GITHUB_REF"
        "recipe-commit=$env:GITHUB_SHA"
        "run=$env:GITHUB_RUN_ID/$env:GITHUB_RUN_ATTEMPT"
        "upstream=$upstream"
        "upstream-tag=$tag"
        "upstream-commit=$commit"
        "patched-git-tree=$patchedTree"
        "source-date-epoch=$env:SOURCE_DATE_EPOCH"
        "cargo-lock-sha256=$lockSha"
        "rust-toolchain=$toolchain"
        "target=$target"
        'cargo-profile=release'
        "runner-image=$env:ImageOS/$env:ImageVersion"
        "msvc-version=$env:VCToolsVersion"
        "msvc-cl=$cl"
        "windows-sdk=$sdkVersion"
    ) + $patchRecords.ToArray() + @(
        "executable=$exeName"
        'executable-machine=AMD64 PE (0x8664)'
        "executable-sha256=$exeSha"
        'validation=compile and file metadata only; no tests or runtime execution'
    )
    if ($stageArtifact) {
        [void][IO.Directory]::CreateDirectory($stage)
        [IO.File]::Copy($exe, (Join-Path $stage $exeName), $false)
        $provenance | Set-Content -LiteralPath (Join-Path $stage 'native-build-provenance.txt') -Encoding utf8NoBOM
    } else {
        Write-Output '::notice::This recipe invocation is provenance only. See the run summary.'
    }
    $summary = @('### MoleHero native Ruffle (compile only)', '', '```text') + $provenance + @('```')
    $summary | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8NoBOM
} finally {
    # This is the unique runner-temp directory created above; never clean the recipe checkout.
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Continue
}
