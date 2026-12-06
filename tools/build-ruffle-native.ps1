# Compile only, on the authorized GitHub-hosted workflow. Do not start the result.
$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or $env:GITHUB_REPOSITORY -cne 'lllcc666/ruffle' -or $env:GITHUB_REF -cne 'refs/heads/molehero' -or $env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$' -or -not $env:GITHUB_WORKSPACE -or -not $env:RUNNER_TEMP -or -not $env:GITHUB_STEP_SUMMARY) {
    throw 'Build is restricted to GitHub-hosted Windows x64 Actions on lllcc666/ruffle:refs/heads/molehero.'
}
$tag = 'v0.8.0'; $commit = 'cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'; $upstream = 'https://github.com/ruffle-rs/ruffle.git'
$target = 'x86_64-pc-windows-msvc'; $toolchain = "1.99.0-$target"; $exeName = 'ruffle-molehero-native-v0.8.0-win64.exe'
# This order is part of the recipe. Check and apply each patch on top of the preceding ones.
$requiredPatches = @(
    'docs/ruffle-native-host-child.patch'
    'docs/ruffle-desktop-shell-and-fonts.patch'
    'docs/ruffle-text-and-fonts.patch'
    'docs/ruffle-avm2-and-loader.patch'
    'docs/ruffle-frame-and-diagnostics.patch'
    'docs/ruffle-wgpu-and-bitmap.patch'
)
$stage = Join-Path $env:RUNNER_TEMP 'molehero-ruffle-native-artifact'; $stageArtifact = $env:MOLEHERO_INSTALL_ARTIFACTS -ceq 'true'
function Invoke-Native([string]$Cmd, [string[]]$ArgsList) { & $Cmd @ArgsList; if ($LASTEXITCODE -ne 0) { throw "$Cmd exited with code $LASTEXITCODE." } }
function Read-Git([string]$Repo, [string[]]$ArgsList) {
    $v = @(Invoke-Native 'git.exe' (@('-C', $Repo) + $ArgsList))
    if ($v.Count -ne 1 -or [string]::IsNullOrWhiteSpace($v[0])) { throw "Unexpected git output for $($ArgsList -join ' ')." }
    return $v[0].Trim()
}
function Assert-Amd64Pe([string]$Path) {
    $r = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($r.BaseStream.Length -lt 64 -or $r.ReadUInt16() -ne 0x5A4D) { throw 'Missing MZ header.' }
        $r.BaseStream.Position = 0x3C; $off = $r.ReadInt32(); $r.BaseStream.Position = $off
        if ($off -lt 64 -or $r.ReadUInt32() -ne 0x00004550 -or $r.ReadUInt16() -ne 0x8664) { throw 'Not AMD64 PE.' }
    } finally { $r.Dispose() }
}
$recipe = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$expectedRecipe = [IO.Path]::GetFullPath((Join-Path $env:GITHUB_WORKSPACE 'native-recipe'))
if ($recipe -ine $expectedRecipe -or (Read-Git $recipe @('rev-parse', '--verify', 'HEAD')) -cne $env:GITHUB_SHA) { throw 'Recipe checkout mismatch.' }
if ($stageArtifact -and (Test-Path -LiteralPath $stage)) { throw "Artifact staging path already exists: $stage" }

# Reuse cached bare upstream mirror + deterministic source path so Cargo fingerprints stay valid across CI runs.
$mirror = Join-Path $env:RUNNER_TEMP 'mrn-upstream.git'; $tagRef = "refs/tags/$tag"
$mirrorOk = (Test-Path -LiteralPath $mirror -PathType Container) -and ((& git.exe -C $mirror rev-parse --verify "$tagRef^{commit}" 2>$null) -ceq $commit)
if (-not $mirrorOk) {
    if (Test-Path -LiteralPath $mirror) { Remove-Item -LiteralPath $mirror -Recurse -Force }
    Invoke-Native 'git.exe' @('init', '--bare', $mirror)
    Invoke-Native 'git.exe' @('-C', $mirror, 'fetch', '--depth=1', '--no-tags', $upstream, "$tagRef`:$tagRef")
    if ((Read-Git $mirror @('rev-parse', '--verify', "$tagRef^{commit}")) -cne $commit) { throw "Upstream $tag commit mismatch." }
}

$source = Join-Path $env:RUNNER_TEMP 'mrn-src'
if (Test-Path -LiteralPath $source) { Remove-Item -LiteralPath $source -Recurse -Force }
try {
    $targetDir = if ($env:MOLEHERO_CARGO_TARGET_DIR) { $env:MOLEHERO_CARGO_TARGET_DIR } else { Join-Path $env:RUNNER_TEMP 'molehero-cargo-target' }
    Invoke-Native 'git.exe' @('clone', '--no-checkout', '--shared', $mirror, $source)
    Invoke-Native 'git.exe' @('-C', $source, 'config', '--local', 'core.longpaths', 'true')
    Invoke-Native 'git.exe' @('-C', $source, 'sparse-checkout', 'set', '--no-cone', '/*', '!/tests/tests/swfs/')
    Invoke-Native 'git.exe' @('-C', $source, 'checkout', '--detach', $commit)
    $env:SOURCE_DATE_EPOCH = Read-Git $source @('show', '--no-patch', '--format=%ct', 'HEAD')
    $patchRecords = [Collections.Generic.List[string]]::new()
    for ($i = 0; $i -lt $requiredPatches.Count; $i++) {
        $rel = $requiredPatches[$i]; $entry = @(Invoke-Native 'git.exe' @('-C', $recipe, 'ls-tree', 'HEAD', '--', $rel))
        if ($entry.Count -ne 1 -or $entry[0] -cnotmatch '^100(?:644|755) blob ([a-f0-9]{40})\t') { throw "Untracked patch: $rel" }
        $patch = Join-Path $recipe $rel
        if ((Read-Git $recipe @('hash-object', '--no-filters', '--', $patch)) -cne $Matches[1]) { throw "Dirty patch: $rel" }
        Invoke-Native 'git.exe' @('-C', $source, 'apply', '--index', '--', $patch)
        $patchRecords.Add("patch-$($i + 1)=$rel sha256=$((Get-FileHash -LiteralPath $patch -Algorithm SHA256).Hash.ToLowerInvariant())")
    }
    $patchedTree = Read-Git $source @('write-tree')
    $lockSha = (Get-FileHash -LiteralPath (Join-Path $source 'Cargo.lock') -Algorithm SHA256).Hash.ToLowerInvariant()
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = @(Invoke-Native $vswhere @('-latest', '-products', '*', '-version', '[17.1,18.0)', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath'))
    if ($vs.Count -ne 1 -or -not $vs[0]) { throw 'Visual Studio 2022 x64 C++ tools not found.' }
    & (Join-Path $vs[0] 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
    $sdkVersion = $env:WindowsSDKVersion -replace '[\\/]+$', ''
    $cl = [IO.Path]::GetFullPath((Get-Command cl.exe -CommandType Application | Select-Object -First 1).Path)
    if (-not ((& rustup.exe toolchain list 2>$null) -match [regex]::Escape($toolchain))) {
        Invoke-Native 'rustup.exe' @('toolchain', 'install', $toolchain, '--profile', 'minimal')
    }
    Push-Location -LiteralPath $source
    try { Invoke-Native 'rustup.exe' @('run', $toolchain, 'cargo', 'build', '--locked', '--release', '--manifest-path', (Join-Path $source 'Cargo.toml'), '--package', 'ruffle_desktop', '--bin', 'ruffle_desktop', '--target', $target, '--target-dir', $targetDir) }
    finally { Pop-Location }
    $exe = Join-Path $targetDir "$target\release\ruffle_desktop.exe"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing executable: $exe" }
    Assert-Amd64Pe $exe; $exeSha = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    $provenance = @(
        "recipe=$env:GITHUB_REPOSITORY@$env:GITHUB_REF", "recipe-commit=$env:GITHUB_SHA", "run=$env:GITHUB_RUN_ID/$env:GITHUB_RUN_ATTEMPT",
        "upstream=$upstream", "upstream-tag=$tag", "upstream-commit=$commit", "patched-git-tree=$patchedTree",
        "source-date-epoch=$env:SOURCE_DATE_EPOCH", "cargo-lock-sha256=$lockSha", "rust-toolchain=$toolchain",
        "target=$target", 'cargo-profile=release', "runner-image=$env:ImageOS/$env:ImageVersion",
        "msvc-version=$env:VCToolsVersion", "msvc-cl=$cl", "windows-sdk=$sdkVersion"
    ) + $patchRecords.ToArray() + @(
        "executable=$exeName", 'executable-machine=AMD64 PE (0x8664)', "executable-sha256=$exeSha",
        'validation=compile and file metadata only; no tests or runtime execution'
    )
    if ($stageArtifact) {
        [void][IO.Directory]::CreateDirectory($stage); [IO.File]::Copy($exe, (Join-Path $stage $exeName), $false)
        $provenance | Set-Content -LiteralPath (Join-Path $stage 'native-build-provenance.txt') -Encoding utf8NoBOM
    }
    (@('### MoleHero native Ruffle (compile only)', '', '```text') + $provenance + @('```')) | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8NoBOM
} finally { Remove-Item -LiteralPath $source -Recurse -Force -ErrorAction Continue }
