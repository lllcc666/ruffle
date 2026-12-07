#Requires -Version 7.0
[CmdletBinding()]
param([switch]$KeepOld)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$watch = [Diagnostics.Stopwatch]::StartNew()
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $vs) { throw 'Visual Studio 2022 C++ Build Tools not found.' }
$vcvars = Join-Path ($vs | Select-Object -First 1) 'VC/Auxiliary/Build/vcvars64.bat'
if (-not (Test-Path -LiteralPath $vcvars -PathType Leaf)) { throw "Missing vcvars64.bat: $vcvars" }
$cmd = "`"$vcvars`" >nul && set"
$variables = & $env:ComSpec /d /s /c $cmd
if ($LASTEXITCODE -ne 0) { throw 'Failed to import Visual Studio environment.' }
foreach ($line in $variables) {
    $i = $line.IndexOf('=')
    if ($i -gt 0) { [Environment]::SetEnvironmentVariable($line.Substring(0, $i), $line.Substring($i + 1), 'Process') }
}
if (-not $env:JAVA_HOME) {
    if (Test-Path -LiteralPath 'D:/jdk-17.0.12+7/bin/java.exe' -PathType Leaf) { $env:JAVA_HOME = 'D:\jdk-17.0.12+7' }
    else {
        $java = Get-Command java.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $java) { throw 'JAVA_HOME is unset and java.exe was not found.' }
        $env:JAVA_HOME = Split-Path -Parent (Split-Path -Parent $java.Source)
    }
}
if (-not (Test-Path -LiteralPath (Join-Path $env:JAVA_HOME 'bin/java.exe') -PathType Leaf)) { throw "Invalid JAVA_HOME: $env:JAVA_HOME" }
$env:RUSTUP_HOME = Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6/rustup'
$env:CARGO_HOME = Join-Path $repo 'build/ruffle-cargo-home'
$env:CARGO_TARGET_DIR = Join-Path $repo 'build/ruffle-final-fresh-check'
$env:PATH = "D:\Rust\.cargo\bin;$env:JAVA_HOME\bin;$env:PATH"
$commit = (& git.exe -C $repo rev-parse --verify HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $commit -notmatch '^[0-9a-f]{40}$') { throw 'Cannot identify recipe commit.' }
$short = (& git.exe -C $repo rev-parse --short=8 HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $short -notmatch '^[0-9a-f]+$') { throw 'Cannot identify short recipe commit.' }
$dirty = [bool](@(& git.exe -C $repo status --porcelain --untracked-files=normal).Count)
if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect source status.' }
$rustc = (& rustc.exe --version | Select-Object -First 1)
if ($LASTEXITCODE -ne 0 -or -not $rustc) { throw 'Cannot identify rustc version.' }
Push-Location -LiteralPath $repo
try {
    & cargo.exe build --locked --release --manifest-path Cargo.toml --package ruffle_desktop --bin ruffle_desktop --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed: $LASTEXITCODE" }
} finally { Pop-Location }
$built = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/ruffle_desktop.exe'
if (-not (Test-Path -LiteralPath $built -PathType Leaf)) { throw "Missing runtime: $built" }
$runtimeRoot = Join-Path $repo 'runtime/native'
$runtimeDir = Join-Path $runtimeRoot "local-$short"
[void][IO.Directory]::CreateDirectory($runtimeDir)
$runtime = Join-Path $runtimeDir 'ruffle.exe'
[IO.File]::Copy($built, $runtime, $true)
$sha = (Get-FileHash -LiteralPath $runtime -Algorithm SHA256).Hash.ToLowerInvariant()
$bytes = (Get-Item -LiteralPath $runtime).Length
$provenance = [ordered]@{
    source_mode = 'direct-local'; recipe_commit = $commit; source_dirty = $dirty
    rustc_version = $rustc; runtime_sha256 = $sha; built_at_utc = [DateTime]::UtcNow.ToString('o')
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
