# 项目维护规范（新会话必读入口）

## 架构与基线

- 仓库根目录直接维护 Ruffle Rust Cargo 工作区；当前源码来自上游 v0.8.0（`cd4cb8f45f144d5a9209f496ee09b60ad136b5b3`）及原 `c01b65fb` 六份补丁的完整改动。日常直接修改根目录源码，不再生成或应用补丁。
- Git 使用非 cone 稀疏检出：检出工作区，同时排除 `tests/tests/swfs/`。上游回归测试和部分资源夹具需要该目录；选择不依赖这些资源的测试目标。
- `launcher/client/` 是 C++20 WebView2 宿主；运行时、UI 和许可证嵌入独立 EXE。最新已有交付为 `D:\new-molehero\Client\摩尔勇士桌面版-战斗装备与运存30帧优化-de2bf33f.exe`，是否解决实际问题仍需用户实机核对。

## 增量开发与交付

1. 在仓库根目录批量修改源码；复用固定共享缓存。一轮最多执行一次合并 `cargo test`，只在修复失败后重跑失败项。
2. 执行 `pwsh -NoProfile -File tools/deliver-desktop.ps1 -LocalBuild -DeliverName '<独立文件名>.exe'`：本机直接增量编译 Ruffle 和宿主，校验 5 项 PE 资源，非覆盖复制到客户端目录。需要保留旧运行时可加 `-KeepOldRuntimes`。
3. 检查结果后将本轮改动合并为一次 `git commit` 和 `git push`。GitHub Actions 是备用直接源码构建，可用 `workflow_dispatch` 或分支推送触发；详见 [开发指南](docs/development.md)。

`provenance.json` 记录提交、源码是否有未提交改动、Rust 版本和运行时 SHA-256；有未提交改动时提交号本身不能唯一标识源码。旧 Actions 运行时继续支持。根目录源代码迁移的下一阶段编译验证通过前，必须保留 `build/ruffle-src/`。

## 只读与安全边界

- 不修改原游戏文件、协议或画质；不启动游戏、Ruffle 或连接游戏服务器，不查看 SharedObjects、账号或密码。原版 Flash Player 正常运行的差异按 Ruffle 兼容性问题排查。
- EXE 落地即完工：交付采用独立文件名，绝不覆盖已有 EXE；输出路径、字节与 SHA-256，随后停止，不重跑无关检查或为进度另做提交。
- 需要时使用 `-VerifyGameInputs` 核对 12 项原版输入。修改 `launcher/client/ui/`、`shell_navigation.h` 或 `shell_paths.h` 时交付前加 `-RunTests` 运行离线夹具；其余情况不重复运行。
- 区分源码分析、构建通过、离线校验和用户实机验证。排查日志时先看 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\host.log` 的 runtime SHA，再看 `runtime-panic.log` 与 `ruffle.log`。游戏原为 25 FPS，宿主锁定 30 FPS 的时序影响需要用户验证。

## 缓存和工作区卫生

- 固定 `RUSTUP_HOME=$env:TEMP\ruffle-pool-UJ6wZSZ6\rustup`，将 `D:\Rust\.cargo\bin` 加入 PATH；`CARGO_HOME=build/ruffle-cargo-home`，`CARGO_TARGET_DIR=build/ruffle-final-fresh-check`。禁止创建平行缓存、检查或源码副本。
- 复用 `build/desktop-de2bf33f`；除明确保留对照外，只保留当前桌面构建、运行时和 `artifacts/MoleHeroDesktop.exe`。保留共享缓存和官方基线输入。
- `build/`、`runtime/`、`artifacts/`、`tools/ffdec/`、`tools/dependencies/`、`docs/audit-data/`、`docs/as3-reference/` 为本地产物或只读证据，不提交。一次性日志、探针、截图、临时脚本和 ZIP 用后清理；长期工具移入正式目录。
- 文档仅在架构或基线配方变化时同步；不要把无关重构绑入交付。更多细节见 [开发指南](docs/development.md)。
