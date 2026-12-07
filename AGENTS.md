# 项目维护规范（新会话必读入口）

## 1. 两层架构与当前基线（10 秒建立全局观）

1. **Ruffle 原生运行时（Rust）**：基于固定上游 `ruffle-rs/ruffle` `v0.8.0`（`cd4cb8f45f144d5a9209f496ee09b60ad136b5b3`），本地编辑复用持久暖源码树 `build/ruffle-src/`。所有运行时修改收敛为 6 份有序子系统补丁（`#01` 宿主子窗口保持原哈希以兼容既有工件校验，`#02–#06` 按正交目录等价合并原 `#01–#28` 全部改动，已由 GitHub Actions 托管编译，`docs/ruffle-*.patch`），通过 GitHub Actions（`lllcc666/ruffle` `molehero` 分支，支持 `push` 与手动 `workflow_dispatch`）编译后安装到 `runtime/native/<commit>/`。
2. **WebView2 桌面宿主（C++20）**：源码位于 `launcher/client/`（[molehero_client.cpp](launcher/client/molehero_client.cpp)、[shell_navigation.h](launcher/client/shell_navigation.h)、[ui/index.html](launcher/client/ui/index.html)），用本机 MSVC 2022 + CMake + WebView2 SDK 编译为单 EXE（[当前工作区产物](build/desktop-de2bf33f/Release/MoleHeroDesktop.exe)），内嵌原生运行时、UI 与许可证；放入 `D:\new-molehero\Client\` 后自动加载同目录 `Client.swf` 并支持原生 TCP 联机。
3. **当前项目进度**：最新交付 `D:\new-molehero\Client\摩尔勇士桌面版-战斗装备与运存30帧优化-de2bf33f.exe`（28,268,544 字节；配方 `de2bf33f6b80033ddc970f4f7bdf595580be1279`；[Actions 47755475311](https://github.com/lllcc666/ruffle/actions/runs/47755475311)；运行时 SHA-256 `da5d4a6de4cc7a068c67ef2469f721a95ebf3568b37cc3fd4744c7d289bff490`；交付 EXE SHA-256 `ba93ba83e2823eb39f2d3cd8bb66f57d4a71c8d1b2d0ef70d3fe4c450491d63d`）。**源码差异已定位**：SWF 9 跨帧子对象构造、重复跳帧及渲染等路径；**托管编译通过**：六份补丁来源哈希一致；**离线校验通过**：补丁顺序应用、宿主路径与 WebView2 夹具、MSVC 2022 Release、5/5 PE 资源和交付后 12/12 原游戏输入；**用户实机已验证：尚未完成**，待用户核对战斗装备、地图与混合画面、文字、卡顿、稳定性和 30 FPS 下的动画与游戏时序。`c601d0f2` 实机日志中一次 290 层 flush 为 20.52 ms，五次逻辑帧为 527–662 ms、对应 213–246 次 `inner_goto`，均为 CPU 墙钟观测。SWF 9 夹具在 Rust 中模拟坐标重置，不执行原游戏 AS3 或 Flash Player，本次未重跑；原游戏设为 25 FPS，宿主 `--frame-rate 30` 会覆盖并锁定播放器帧率。

## 2. 新会话快速分流（按用户意图直达）

| 场景 | 第一步动作 | 详查文档 |
|---|---|---|
| 用户反馈实机崩溃 / 卡顿 / 字体 / 日志 | 先查 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\host.log` 的 `runtime-sha256` 确认实际运行版本，再看 `runtime-panic.log` 与 `ruffle.log` | [运行时兼容跟踪](docs/runtime-compatibility.md) |
| 需要修改或新增 Ruffle Rust 补丁 | 同步 `build/ruffle-src/`，批量编辑并运行一次合并测试，导出正交 LF 补丁后推送 CI；新增或改名补丁时**双处同步**配方 | [开发与 GitHub 协同指南](docs/development.md) |
| 需要修改桌面 UI / C++ 宿主 / 编译交付 | 修改 `launcher/client/`；改到 `ui/`、`shell_navigation.h` 或 `shell_paths.h` 时在交付前跑离线夹具，再用 MSVC 编译、`verify-embedded-resources.ps1` 核验并交付独立命名 EXE | [WebView2 桌面客户端说明](docs/desktop-webview2-client.md) |
| 需要核查原版 SWF / AS3 调用依据 | 查阅已定点反编译的 28 个 AS3 类与字节码报告（只读证据，不改游戏） | [AS3 证据库](docs/as3-reference/README.md) |

## 3. Git Sparse-Checkout、GitHub 插件与补丁铁律

- **根目录工作树 + 插件优先**：仓库根目录 `.git` 已通过 `sparse-checkout`（`--no-cone`）绑定 `https://github.com/lllcc666/ruffle.git`（`molehero`）。直接调用内置 `github_repo`、`github_run`、`github_api`、`github_task` 操作远端仓库与 Actions，**可免克隆直读 `ruffle-rs/ruffle@cd4cb8f4...` 任意文件**；不再另建裸库、临时克隆或手写 `curl` 轮询。
- **补丁双处同步**：新增、重命名或调整 `docs/ruffle-*.patch` 顺序时，**必须同步修改** [build-ruffle-native.ps1](tools/build-ruffle-native.ps1)（`$requiredPatches`）和 [build-ruffle-native.yml](.github/workflows/build-ruffle-native.yml)（`sparse-checkout` 列表），且补丁保持 LF 换行（`core.autocrlf=false`）。
- **补丁按序累积且子系统正交**：`#02`（`desktop/` 字体与日志）构建在 `#01`（`ruffle-native-host-child.patch`）之上，而 `#02–#06` 五份子系统补丁按目录域完全正交无重叠；验证补丁时仍统一按 `#01 → #06`（即 `$requiredPatches`）顺序叠加在 `v0.8.0` 上测试。

## 4. 交付边界、只读保护与日志/磁盘速查

- **EXE 落地即完工**：将独立命名的单 EXE 复制到 `D:\new-molehero\Client\`，禁止覆盖已有 EXE；打印路径、字节和 SHA-256，并清理旧 `build/desktop-*` 后结束交付。客户端内所有原游戏文件只读。
- **交付前验证**：默认编译并核验 5 项 PE 资源；确有需要时用 [deliver-desktop.ps1](tools/deliver-desktop.ps1) 的 `-VerifyGameInputs` 对照 [输入基线](docs/audit-data/desktop-client-input-baseline.tsv) 校验 12 项原游戏输入。改动 `launcher/client/ui/`、`shell_navigation.h` 或 `shell_paths.h` 时，交付前使用 `-RunTests` 运行 [离线夹具](launcher/client/tests/README.md)；未改动时不要重跑。
- **只读与实机边界**：本机只做源码审查、编译、资源校验和离线夹具，严禁启动游戏、Ruffle 或连接游戏服。结论区分 `源码差异已定位`、`托管编译通过`、`离线校验通过`、`用户实机已验证`。
- **兼容性归因**：原版 Flash Player 正常运行的 AS3 差异按 Ruffle 兼容性回归处理，不改游戏文件、协议或画质；宿主锁定 30 FPS 的计时影响待实机验证。战斗掉帧排查帧推进、离屏渲染和 AVM2 热路径，跳过 FSR 集成。
- **实机数据路径**：日志在 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\`（UTF-16LE 的 `host.log` 记录运行时版本，另有 `ruffle.log`、`runtime-panic.log`）；存档复用 `%LOCALAPPDATA%\ruffle\SharedObjects`，不查看或输出账号密码。
- **暖源码树**：`build/ruffle-src/` 持久原地复用，不再每轮删除重解压；同步会丢弃树内未导出的改动，先导出或保存。
- **固定缓存**：`RUSTUP_HOME=$env:TEMP\ruffle-pool-UJ6wZSZ6\rustup`（配合 `D:\Rust\.cargo\bin`）、`CARGO_HOME=build/ruffle-cargo-home`、`CARGO_TARGET_DIR=build/ruffle-final-fresh-check`；禁止新建平行 `ruffle-*-check`、`*-baseline`、`*-target` 或带后缀的检查目录。
- **磁盘卫生**：复用 `build/desktop-de2bf33f`，`build/desktop*` 和 `runtime/native/` 分别只保留当前最新一份，`artifacts/` 只保留最新 `MoleHeroDesktop.exe`。`build/`、`runtime/`、`artifacts/`、`tools/ffdec/`、`tools/dependencies/`、`docs/audit-data/` 和 `docs/as3-reference/` 已忽略；官方基线输入和共享缓存须保留。
- **临时文件**：一次性 `build/ruffle-patch-check`、`build/fixture-*`、`$env:TEMP\molehero-webview2-fixture-*`、探针、临时脚本、ZIP 和日志用后立即清理；长期复用的脚本或夹具转入 `tools/audit/` 或 `launcher/client/tests/`。

## 5. 多代理高效协作与编译预算铁律

- **交付后停止**：严禁重新计算未改动的 12 项游戏基线、重跑未改动的宿主 UI/路径夹具、反复润色文档，或为更新进度再次 commit / push。
- **文档与提交**：常规交付无需逐版修改 [运行时兼容跟踪](docs/runtime-compatibility.md)；仅架构或基线配方发生变化时，在交付前同步文档并合并到一次提交，不为交付后的进度做第二次提交或推送。
- **三步工作流**：① `pwsh -File tools/sync-ruffle-worktree.ps1`；② 批量编辑、使用固定缓存运行一次合并 `cargo test`，再 `pwsh -File tools/export-patches.ps1`；③ 推送后 `pwsh -File tools/install-actions-build.ps1 -RunId <id>`，再 `pwsh -File tools/deliver-desktop.ps1 -DeliverName <独立文件名>`。详见开发指南。
- **编译预算**：合并修改后统一验证；全轮最多一次合并 `cargo test`，仅修复编译或断言报错后重跑失败项，基线哈希不重复计算。
- **协作与范围**：并行任务按独立目录划分修改范围，统一构建；不要把非必要重构绑入核心交付。运行中的写入任务被接管前先停止并确认其已结束。

补丁及本地验证流程见 [开发与 GitHub 协同指南](docs/development.md)。
