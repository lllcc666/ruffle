# 开发与 GitHub 协同指南

Ruffle 源码直接维护在仓库根目录，基于 v0.8.0 和原 `c01b65fb` 六补丁的合并状态。Git 非 cone 稀疏检出排除 `tests/tests/swfs/`；该目录被上游回归测试使用，运行测试时应选择不依赖它的目标。

## 本机增量工作流

使用 Windows、PowerShell 7、VS 2022 C++ Build Tools、JDK、Rust 和 WebView2 SDK。批量修改后，在 VS x64 开发环境中使用固定缓存最多运行一轮合并测试，例如：

```powershell
$env:RUSTUP_HOME = Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6\rustup'
$env:CARGO_HOME = Join-Path (Get-Location) 'build/ruffle-cargo-home'
$env:CARGO_TARGET_DIR = Join-Path (Get-Location) 'build/ruffle-final-fresh-check'
$env:PATH = "D:\Rust\.cargo\bin;$env:PATH"
cargo test --offline --locked -p ruffle_core -p ruffle_render_wgpu
pwsh -NoProfile -File tools/deliver-desktop.ps1 -LocalBuild -DeliverName '<独立文件名>.exe'
git add -A
git commit -m '<描述>'
git push origin molehero
```

如用户限制编译或测试，以用户指令为准。`-LocalBuild` 自动导入 VS 2022 x64 环境，优先使用 `JAVA_HOME`，否则探测指定 JDK 或 PATH；直接在根目录编译 `ruffle_desktop`，并复用上述固定缓存。结果安装到 `runtime/native/local-<git-short>/ruffle.exe`，附带 `provenance.json`。源码有未提交改动时记录 `source_dirty`，此时提交号不是源码的完整身份。

交付脚本继续增量构建宿主并校验 5 项 PE 资源，复制到 `D:\new-molehero\Client\` 时不覆盖已有文件，输出路径、字节和 SHA-256；旧运行时仍可通过 `-Commit`、`-RuntimeDir` 或唯一已安装运行时使用。默认清理旧运行时；使用 `-KeepOldRuntimes` 保留。必要时用 `-VerifyGameInputs` 核对 12 项原游戏输入；修改 UI 或路径相关宿主文件时加 `-RunTests`。

## 云端备用构建

[Actions 工作流](../.github/workflows/build-ruffle-native.yml) 检出当前源码并排除大型测试资源，直接执行锁定依赖的 Windows x64 release 构建，上传运行时及直接源码来源 JSON。安装方式：

```powershell
pwsh -NoProfile -File tools/install-actions-build.ps1 -RunId '<Actions运行ID>'
pwsh -NoProfile -File tools/deliver-desktop.ps1 -DeliverName '<独立文件名>.exe'
```

安装器校验仓库、提交、运行编号、目标、PE 架构和运行时 SHA-256。也可指定 `-Commit` 和 `-ArtifactPath` 安装已下载工件；`-KeepOld` 保留旧运行时。GitHub 插件可直接查看源码、工作流和失败日志，无需创建额外克隆。

## 边界和卫生

禁止修改客户端原游戏文件，禁止启动游戏、Ruffle 或连接游戏服务器，不查看 SharedObjects。EXE 落地即结束交付；不重复运行未改动的基线和夹具。固定复用 `build/desktop-de2bf33f` 与共享 Cargo 缓存，不创建平行缓存或检查目录。临时探针、ZIP、日志和截图用后清理；官方基线输入和共享缓存保留。迁移后的下一阶段编译验证通过前，保留 `build/ruffle-src/` 不动。
