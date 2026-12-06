# HardLight 着色器与像素校验

夹具直接读取传入的 Ruffle 源码目录中的 WGSL，先运行 Naga 校验，再在 DX12 上检查透明、半透明、不透明目标和透明源的四组像素。它不启动游戏，也不能替代原版 Flash 或游戏实机对照。

在仓库根目录的 PowerShell 中运行：

```powershell
pwsh -NoProfile -File ./tools/validate-ruffle-patches.ps1 -KeepSource
$ruffleSource = Join-Path (Get-Location) 'build/ruffle-patch-check/source/ruffle-cd4cb8f45f144d5a9209f496ee09b60ad136b5b3'
$env:CARGO_HOME = Join-Path (Get-Location) 'build/ruffle-cargo-home'
$env:CARGO_TARGET_DIR = Join-Path (Get-Location) 'build/ruffle-final-fresh-check'
cargo run --offline --locked --manifest-path tools/audit/Cargo.toml --bin hardlight-wgsl-validate -- $ruffleSource
cargo run --offline --locked --manifest-path tools/audit/Cargo.toml --bin hardlight-pixel-test -- $ruffleSource
Remove-Item -LiteralPath (Join-Path (Get-Location) 'build/ruffle-patch-check') -Recurse -Force
```

使用已缓存的 Rust、Naga 和 wgpu 依赖；若本机尚无对应依赖，去掉 `--offline`。测试不要求保留多个源码副本或目标目录。
