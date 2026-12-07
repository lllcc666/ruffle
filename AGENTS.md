# 项目维护规范（新会话必读入口）

## 1. 两层架构与当前基线（10 秒建立全局观）

1. **Ruffle 原生运行时（Rust）**：基于固定上游 `ruffle-rs/ruffle` `v0.8.0`（`cd4cb8f45f144d5a9209f496ee09b60ad136b5b3`），**本地不检出 Rust 源码**。所有运行时修改收敛为 6 份有序子系统补丁（`#01` 宿主子窗口保持原哈希以兼容既有工件校验，`#02–#06` 按正交目录等价合并原 `#01–#28` 全部改动，已由 GitHub Actions 托管编译，`docs/ruffle-*.patch`），通过 GitHub Actions（`lllcc666/ruffle` `molehero` 分支，支持 `push` 与手动 `workflow_dispatch`）编译后安装到 `runtime/native/<commit>/`。
2. **WebView2 桌面宿主（C++20）**：源码位于 `launcher/client/`（[molehero_client.cpp](launcher/client/molehero_client.cpp)、[shell_navigation.h](launcher/client/shell_navigation.h)、[ui/index.html](launcher/client/ui/index.html)），用本机 MSVC 2022 + CMake + WebView2 SDK 编译为单 EXE（[当前工作区产物](build/desktop-de2bf33f/Release/MoleHeroDesktop.exe)），内嵌原生运行时、UI 与许可证；放入 `D:\new-molehero\Client\` 后自动加载同目录 `Client.swf` 并支持原生 TCP 联机。
3. **当前项目进度**：最新交付 `D:\new-molehero\Client\摩尔勇士桌面版-战斗装备与运存30帧优化-de2bf33f.exe`（28,268,544 字节；配方 `de2bf33f6b80033ddc970f4f7bdf595580be1279`；[Actions 47755475311](https://github.com/lllcc666/ruffle/actions/runs/47755475311)；运行时 SHA-256 `da5d4a6de4cc7a068c67ef2469f721a95ebf3568b37cc3fd4744c7d289bff490`；交付 EXE SHA-256 `ba93ba83e2823eb39f2d3cd8bb66f57d4a71c8d1b2d0ef70d3fe4c450491d63d`）。**源码差异已定位**：SWF 9 跨帧子对象构造、重复跳帧及渲染等路径；**托管编译通过**：六份补丁来源哈希一致；**离线校验通过**：补丁顺序应用、宿主路径与 WebView2 夹具、MSVC 2022 Release、5/5 PE 资源和交付后 12/12 原游戏输入；**用户实机已验证：尚未完成**，待用户核对战斗装备、地图与混合画面、文字、卡顿、稳定性和 30 FPS 下的动画与游戏时序。`c601d0f2` 实机日志中一次 290 层 flush 为 20.52 ms，五次逻辑帧为 527–662 ms、对应 213–246 次 `inner_goto`，均为 CPU 墙钟观测。SWF 9 夹具在 Rust 中模拟坐标重置，不执行原游戏 AS3 或 Flash Player，本次未重跑；原游戏设为 25 FPS，宿主 `--frame-rate 30` 会覆盖并锁定播放器帧率。

## 2. 新会话快速分流（按用户意图直达）

| 场景 | 第一步动作 | 详查文档 |
|---|---|---|
| 用户反馈实机崩溃 / 卡顿 / 字体 / 日志 | 先查 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\host.log` 的 `runtime-sha256` 确认实际运行版本，再看 `runtime-panic.log` 与 `ruffle.log` | [运行时兼容跟踪](docs/runtime-compatibility.md) |
| 需要修改或新增 Ruffle Rust 补丁 | 用 `github_repo` 读上游 `v0.8.0` 源码，对照冲突矩阵编写 LF 补丁，**双处同步**配方后用 `validate-ruffle-patches.ps1` / `check-ruffle-local.ps1` 在固定缓存原地预演 `git apply` 与本地 `cargo check` 再推送 CI | [开发与 GitHub 协同指南](docs/development.md) |
| 需要修改桌面 UI / C++ 宿主 / 编译交付 | 修改 `launcher/client/`；改到 `ui/` 或 `shell_navigation.h` 时先跑离线夹具，再用 MSVC 编译、`verify-embedded-resources.ps1` 核验并交付独立命名 EXE | [WebView2 桌面客户端说明](docs/desktop-webview2-client.md) |
| 需要核查原版 SWF / AS3 调用依据 | 查阅已定点反编译的 28 个 AS3 类与字节码报告（只读证据，不改游戏） | [AS3 证据库](docs/as3-reference/README.md) |

## 3. Git Sparse-Checkout、GitHub 插件与补丁铁律

- **根目录工作树 + 插件优先**：仓库根目录 `.git` 已通过 `sparse-checkout`（`--no-cone`）绑定 `https://github.com/lllcc666/ruffle.git`（`molehero`）。直接调用内置 `github_repo`、`github_run`、`github_api`、`github_task` 操作远端仓库与 Actions，**可免克隆直读 `ruffle-rs/ruffle@cd4cb8f4...` 任意文件**；不再另建裸库、临时克隆或手写 `curl` 轮询。
- **补丁双处同步**：新增、重命名或调整 `docs/ruffle-*.patch` 顺序时，**必须同步修改** [build-ruffle-native.ps1](tools/build-ruffle-native.ps1)（`$requiredPatches`）和 [build-ruffle-native.yml](.github/workflows/build-ruffle-native.yml)（`sparse-checkout` 列表），且补丁保持 LF 换行（`core.autocrlf=false`）。
- **补丁按序累积且子系统正交**：`#02`（`desktop/` 字体与日志）构建在 `#01`（`ruffle-native-host-child.patch`）之上，而 `#02–#06` 五份子系统补丁按目录域完全正交无重叠；验证补丁时仍统一按 `#01 → #06`（即 `$requiredPatches`）顺序叠加在 `v0.8.0` 上测试。

## 4. 交付边界、只读保护与日志/磁盘速查

- **游戏只读 & 验证分工**：`D:\new-molehero\Client\` 内原游戏文件只读；向该目录交付时只新增独立命名的单 EXE，并对照 [输入基线](docs/audit-data/desktop-client-input-baseline.tsv) 核验 12 项核心输入。本机仅执行源码审查、MSVC 编译、PE 资源核验（[verify-embedded-resources.ps1](tools/verify-embedded-resources.ps1)）及离线夹具（[tests/README.md](launcher/client/tests/README.md)）；**不启动游戏、Ruffle 或连接游戏服代替用户测试**。结论严格区分四级状态：`源码差异已定位`、`托管编译通过`、`离线校验通过`、`用户实机已验证`。
- **兼容性归因原则**：原版 Flash Player 可正常运行同一套 AS3，所有卡顿、渲染、字体或网络差异按 Ruffle 兼容性回归处理（不改游戏文件、协议或画质；本次以宿主参数覆盖并锁定 30 FPS，计时影响待实机验证）；已知宿主 CPU/GPU 总体占用正常，战斗掉帧从帧推进、离屏渲染与 AVM2 热路径排查；跳过 FSR 集成。
- **用户实机路径速查**：
  - 日志目录：`%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\`（`host.log` 为 UTF-16LE 版本横幅、`ruffle.log` 为追加运行日志、`runtime-panic.log` 为 panic/wgpu 致命错误捕获）
  - 存档复用：`%LOCALAPPDATA%\ruffle\SharedObjects`（不查看或输出账号密码）
- **磁盘卫生与缓存复用纪律（先复用、后清理）**：
  - `build/`、`runtime/`、`artifacts/`、`tools/ffdec/`、`tools/dependencies/`、`docs/audit-data/`、`docs/as3-reference/` 已加入 `.gitignore`；`runtime/native/` 仅保留当前活跃版本（1 份），`artifacts/` 仅保留唯一最新 `MoleHeroDesktop.exe`。
  - **固定路径原地复用（严禁平行副本）**：保留本地 `cargo check` / 单元测试能力时，`RUSTUP_HOME` 固定 `$env:TEMP\ruffle-pool-UJ6wZSZ6\rustup`（配合 `D:\Rust\.cargo\bin`）、`CARGO_HOME` 固定 `build/ruffle-cargo-home`、`CARGO_TARGET_DIR` 固定 `build/ruffle-final-fresh-check`；**严禁**为单次检查新建 `build/ruffle-*-check`、`*-baseline`、`*-target` 或带 UUID/后缀的 `ruffle-patch-check-*`。
  - **构建上限 = 1 & 探针转正**：`build/desktop*` 仅保留当前最新交付配方对应的 1 份构建目录，新版验证通过后立即删除旧版；有长期复用价值的验证脚本/夹具必须转正移入 `tools/audit/` 或 `launcher/client/tests/`，不得以散落探针堆在 `build/`。
  - **任务结束前必清**：一次性产物（`build/ruffle-patch-check`、WebView2 夹具运行目录 `build/fixture-*` / `$env:TEMP\molehero-webview2-fixture-*`、`*-probe.*`、临时 `.ps1`/ZIP/日志）验证结束后必须立即删除；非共享缓存的可再生历史副本一旦被替代即可安全清理。

## 5. 多代理高效协作与编译预算铁律

- **调研一次到底、步数止损**：沿调用链一次读全关联类和上游源码，禁止只查半程回传；单次调研 ≤ 15 次工具调用。时序或行为争议最多做 1 轮源码分析，第 2 轮直接编写最小离线复现单测取得红灯实证，禁止多轮纸上辩论。
- **调研与编码硬隔离**：超过约 60 步或背负重调研历史的子代理不得复用做重编码；调研只产出 ≤ 30 行施工蓝图，编码一律启用全新 0 历史轻量代理。
- **Edit / Build 解耦**：多份正交补丁或跨目录修改按目录分给多个轻量代理并行，只改源码、禁跑 `cargo` / `cmake`；全部改完后由 1 个专职构建代理统一执行 1 次合并编译测试、1 次导出、1 次校验。
- **编译与哈希预算**：编码阶段禁止改一块编一块；全轮编码最多 1 次合并 `cargo test`，仅编译或断言报错修复后复跑报错项。禁止中途反复计算基线哈希，仅在补丁导出后一次性核算。
- **零跨代理通信**：并行正交任务首行明文禁止查询其他子代理状态、发消息协调或等待他人；完工即交卷。
- **小改动 3 步极速通道**：少于 20 行的独立改动固定由 0 历史轻量代理在 3 步内完成：改代码 → 编测 → 汇报；严禁拖延。
- **核心交付与重构分层**：先以最短路径完成核心缺陷修复及高 ROI 性能、内存改动，跑绿后交付；不要把大面积非必要美化重构绑入关键路径。
- **中断止损与先停后换**：替代或接管运行中子代理前，必须先调用 `interrupt_agent`，并经 `delegate_status` 确认其 `ended` 且租约释放，严禁凭推断启动重叠写代理；巡检无实质进展时第 1 次直接纠偏收口，第 2 次直接中断并切换 0 历史轻量代理接管。

补丁及本地验证流程见 [开发与 GitHub 协同指南](docs/development.md)。
