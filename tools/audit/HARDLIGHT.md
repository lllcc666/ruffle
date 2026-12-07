# HardLight 着色器与像素校验

夹具直接读取仓库源码中的 WGSL，先运行 Naga 校验，再在 DX12 上检查透明、半透明、不透明目标和透明源的四组像素。它不启动游戏，也不能替代原版 Flash 或游戏实机对照。

在授权执行测试时，从仓库根目录运行：

```powershell
$ruffleSource = (Get-Location).Path
$env:CARGO_HOME = Join-Path $ruffleSource 'build/ruffle-cargo-home'
$env:CARGO_TARGET_DIR = Join-Path $ruffleSource 'build/ruffle-final-fresh-check'
cargo run --offline --locked --manifest-path tools/audit/Cargo.toml --bin hardlight-wgsl-validate -- $ruffleSource
cargo run --offline --locked --manifest-path tools/audit/Cargo.toml --bin hardlight-pixel-test -- $ruffleSource
```

使用已缓存的 Rust、Naga 和 wgpu 依赖；若本机尚无对应依赖，去掉 `--offline`。不需要额外源码副本或目标目录。
