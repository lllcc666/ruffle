# GitHub-hosted Windows x64 only. Compile, inspect the PE, and stage; never launch it.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or
    $env:RUNNER_OS -cne 'Windows' -or $env:RUNNER_ARCH -cne 'X64' -or
    $env:GITHUB_REPOSITORY -cne 'lllcc666/ruffle' -or $env:GITHUB_REF -cne 'refs/heads/molehero' -or
    $env:GITHUB_SHA -cnotmatch '^[0-9a-f]{40}$' -or -not $env:GITHUB_WORKSPACE -or
    -not $env:RUNNER_TEMP -or -not $env:GITHUB_STEP_SUMMARY) {
    throw 'Build is restricted to GitHub-hosted Windows x64 Actions on lllcc666/ruffle:molehero.'
}

$upstream = 'https://github.com/ruffle-rs/ruffle.git'
$tag = 'v0.8.0'
$commit = 'cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$target = 'x86_64-pc-windows-msvc'
$toolchain = "1.99.0-$target"
$wasmTarget = 'wasm32-unknown-unknown'
$bindgen = '0.2.127'
$sdkVersion = '1.0.3595.46'
# Microsoft NuGet package, SHA-512 pinned from the matching vcpkg WebView2 port.
$sdkSha = 'cce1e82cc057469ada77c116b9192957e83553c32fb794874dc7723148a81408b1d9d544e6eb4b61c2fe1ce99b6b8a705068f8f0e037eb39b556f7a093674fad'
$patches = @(
    'docs/ruffle-avm2-cn-gb.patch'
    'docs/ruffle-blank-bitmap-upload.patch'
    'docs/ruffle-chat-device-font-fallback.patch'
    'docs/ruffle-dictionary-weak-keys.patch'
    'docs/ruffle-frame-budget.patch'
    'docs/ruffle-loader-stop-display-content.patch'
    'docs/ruffle-movieclip-label-cache.patch'
    'docs/ruffle-simsun-strikes.patch'
    'docs/ruffle-urlloader-semantics.patch'
)

function Invoke-Tool([string]$Command, [string[]]$Arguments) {
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Command exited with code $LASTEXITCODE." }
}

function Read-Value([string]$Command, [string[]]$Arguments) {
    $result = @(Invoke-Tool $Command $Arguments)
    if ($result.Count -ne 1 -or [string]::IsNullOrWhiteSpace($result[0])) { throw "Expected a single response from $Command." }
    return $result[0].Trim()
}

function Read-Git([string]$Root, [string[]]$Arguments) {
    Read-Value 'git.exe' (@('-C', $Root) + $Arguments)
}

function Read-Hash([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Assert-Amd64Pe([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    $reader = [IO.BinaryReader]::new($stream)
    try {
        if ($stream.Length -lt 256 -or $reader.ReadUInt16() -ne 0x5a4d) { throw 'Missing DOS PE header.' }
        $stream.Position = 0x3c
        $offset = $reader.ReadUInt32()
        if ($offset -lt 0x40 -or $offset -gt $stream.Length - 26) { throw 'Invalid PE offset.' }
        $stream.Position = $offset
        if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) { throw 'Expected an AMD64 PE image.' }
        $stream.Position = $offset + 24
        if ($reader.ReadUInt16() -ne 0x020b) { throw 'Expected a PE32+ optional header.' }
    } finally { $reader.Dispose() }
}

$recipe = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$expectedRecipe = [IO.Path]::GetFullPath((Join-Path $env:GITHUB_WORKSPACE 'webview2-recipe'))
if ($recipe -ine $expectedRecipe -or
    [IO.Path]::GetFullPath((Read-Git $recipe @('rev-parse', '--show-toplevel'))) -ine $expectedRecipe -or
    (Read-Git $recipe @('rev-parse', '--verify', 'HEAD')) -cne $env:GITHUB_SHA) {
    throw 'The build recipe is not the exact workflow head commit.'
}

$stage = Join-Path $env:RUNNER_TEMP 'molehero-webview2-artifact'
if (Test-Path -LiteralPath $stage) { throw 'The dedicated artifact stage already exists.' }
$work = Join-Path $env:RUNNER_TEMP ('mrw-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($work)
$staged = $false
try {
    $source = Join-Path $work 'source'
    $web = Join-Path $source 'web'
    $hostBuild = Join-Path $work 'host-build'
    $hostBin = Join-Path $work 'host-bin'
    $sdk = Join-Path $work 'sdk'
    $sdkZip = Join-Path $work 'webview2-sdk.zip'
    $tagRef = "refs/tags/$tag"
    Invoke-Tool 'git.exe' @('init', '--initial-branch=build', $source)
    Invoke-Tool 'git.exe' @('-C', $source, 'config', '--local', 'core.longpaths', 'true')
    Invoke-Tool 'git.exe' @('-C', $source, 'fetch', '--depth=1', '--no-tags', $upstream, ($tagRef + ':' + $tagRef))
    if ((Read-Git $source @('rev-parse', '--verify', "$tagRef^{commit}")) -cne $commit) { throw 'Upstream tag moved.' }
    Invoke-Tool 'git.exe' @('-C', $source, 'checkout', '--detach', $commit)
    if ((Read-Git $source @('rev-parse', '--verify', 'HEAD')) -cne $commit) { throw 'Wrong upstream checkout.' }
    $env:SOURCE_DATE_EPOCH = Read-Git $source @('show', '--no-patch', '--format=%ct', 'HEAD')

    $patchRecords = foreach ($relative in $patches) {
        $path = Join-Path $recipe $relative
        $entry = Read-Git $recipe @('ls-tree', 'HEAD', '--', $relative)
        if ($entry -cnotmatch '^100644 blob ([0-9a-f]{40})\s' -or -not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Missing regular patch in recipe: $relative."
        }
        $blob = $Matches[1]
        if ((Read-Git $recipe @('hash-object', '--no-filters', '--', $path)) -cne $blob) { throw "Patch checkout differs: $relative." }
        Invoke-Tool 'git.exe' @('-C', $source, 'apply', '--index', '--check', '--', $path) | Out-Host
        Invoke-Tool 'git.exe' @('-C', $source, 'apply', '--index', '--', $path) | Out-Host
        "patch-$([IO.Path]::GetFileNameWithoutExtension($relative))=$(Read-Hash $path)"
    }
    $tree = Read-Git $source @('write-tree')
    $cargoLock = Read-Hash (Join-Path $source 'Cargo.lock')
    $npmLock = Read-Hash (Join-Path $web 'package-lock.json')

    if ((Read-Value 'node.exe' @('--version')) -cne 'v26.12.1' -or
        (Read-Value 'npm.cmd' @('--version')) -cne '11.20.0') { throw 'Unexpected Node.js/npm pair.' }
    Invoke-Tool 'java.exe' @('-version')
    Invoke-Tool 'rustup.exe' @('toolchain', 'install', $toolchain, '--profile', 'minimal', '--target', $wasmTarget)
    $env:RUSTUP_TOOLCHAIN = $toolchain
    $bindgenRoot = Join-Path $work 'bindgen'
    Invoke-Tool 'cargo.exe' @('install', '--locked', 'wasm-bindgen-cli', '--version', $bindgen, '--root', $bindgenRoot)
    $env:PATH = (Join-Path $bindgenRoot 'bin') + [IO.Path]::PathSeparator + $env:PATH
    if ((Read-Value 'wasm-bindgen.exe' @('--version')) -cne "wasm-bindgen $bindgen") { throw 'Unexpected wasm-bindgen binary.' }
    $env:NODE_ENV = 'production'
    $env:WASM_SOURCE = 'cargo'
    Push-Location -LiteralPath $web
    try {
        # Dev dependencies include TypeScript and esbuild: keep them for compilation.
        Invoke-Tool 'npm.cmd' @('ci', '--include=dev', '--no-audit', '--no-fund')
        Invoke-Tool 'npm.cmd' @('run', 'build', '--workspace=ruffle-core')
        Invoke-Tool 'npm.cmd' @('run', 'build', '--workspace=ruffle-selfhosted')
    } finally { Pop-Location }

    $dist = Join-Path $web 'packages/selfhosted/dist'
    $js = Join-Path $dist 'ruffle.js'
    if (-not (Test-Path -LiteralPath $js -PathType Leaf)) { throw 'Self-hosted Ruffle JS was not built.' }
    $wasm = @(Get-ChildItem -LiteralPath $dist -Filter 'ruffle_web_bg.*.wasm' -File | Sort-Object Name)
    if ($wasm.Count -ne 1 -or $wasm[0].Length -eq 0) { throw 'Expected one non-empty, hashed WebAssembly resource.' }

    Invoke-WebRequest -Uri "https://www.nuget.org/api/v2/package/Microsoft.Web.WebView2/$sdkVersion" -OutFile $sdkZip
    if ((Get-FileHash -LiteralPath $sdkZip -Algorithm SHA512).Hash.ToLowerInvariant() -cne $sdkSha) { throw 'WebView2 SDK SHA-512 mismatch.' }
    Expand-Archive -LiteralPath $sdkZip -DestinationPath $sdk
    $launcher = Join-Path $recipe 'launcher'
    Invoke-Tool 'cmake.exe' @('-S', $launcher, '-B', $hostBuild, '-G', 'Visual Studio 17 2022', '-A', 'x64',
        "-DMOLEHERO_WEB_DIST:PATH=$dist", "-DMOLEHERO_WEBVIEW2_SDK:PATH=$sdk", "-DCMAKE_RUNTIME_OUTPUT_DIRECTORY_RELEASE:PATH=$hostBin")
    Invoke-Tool 'cmake.exe' @('--build', $hostBuild, '--config', 'Release', '--target', 'MoleHero-WebView2', '--parallel', '2')

    $exeName = 'MoleHero-WebView2.exe'
    $exe = Join-Path $hostBin $exeName
    Assert-Amd64Pe $exe
    $provenance = @(
        "recipe=$env:GITHUB_REPOSITORY@$env:GITHUB_REF"
        "recipe-commit=$env:GITHUB_SHA"
        "run=$env:GITHUB_RUN_ID/$env:GITHUB_RUN_ATTEMPT"
        "upstream=$upstream"
        "upstream-tag=$tag"
        "upstream-commit=$commit"
        "patched-git-tree=$tree"
        "source-date-epoch=$env:SOURCE_DATE_EPOCH"
        "cargo-lock-sha256=$cargoLock"
        "npm-lock-sha256=$npmLock"
        "rust-toolchain=$toolchain"
        "target=$target"
        "wasm-target=$wasmTarget"
        "wasm-bindgen=$bindgen"
        'node=v26.12.1'
        'npm=11.20.0'
        "webview2-sdk=$sdkVersion"
        "webview2-sdk-sha512=$sdkSha"
        "runner-image=$env:ImageOS/$env:ImageVersion"
        "ruffle-js-sha256=$(Read-Hash $js)"
        "ruffle-wasm=$($wasm[0].Name)"
        "ruffle-wasm-sha256=$(Read-Hash $wasm[0].FullName)"
        "executable=$exeName"
        'executable-machine=AMD64 PE (0x8664)'
        "executable-bytes=$((Get-Item -LiteralPath $exe).Length)"
        "executable-sha256=$(Read-Hash $exe)"
    ) + @($patchRecords)
    [void][IO.Directory]::CreateDirectory($stage)
    $staged = $true
    [IO.File]::Copy($exe, (Join-Path $stage $exeName), $false)
    $provenance | Set-Content -LiteralPath (Join-Path $stage 'webview2-build-provenance.txt') -Encoding utf8NoBOM
    $provenance | Write-Output
    (@('### MoleHero WebView2 (compile only)', '') + @($provenance | ForEach-Object { '    ' + $_ })) |
        Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Encoding utf8NoBOM
} catch {
    if ($staged) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction Continue }
    throw
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction Continue
}
