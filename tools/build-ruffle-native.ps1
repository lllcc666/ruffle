#Requires -Version 7.0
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
