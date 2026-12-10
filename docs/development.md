# 开发与工作流

本机为 Windows + PowerShell 7、VS 2022 C++ x64、JDK、Rust 与 WebView2 SDK。定制 Ruffle v0.8.0 引擎源码位于同级独立仓 `../new-ruffle`（`MOLEHERO_RUFFLE_ROOT` 可覆盖，`Get-MhRuffleRepo` 解析），本仓保留宿主与工具链；双仓共用本仓 `build/` 下的共享 Cargo 缓存。红线与边界见 [AGENTS.md](../AGENTS.md)，轮次与指标见 [轮次台账](ROUNDS.md)。新对话先读 [活体交接单](HANDOFF.md)，找源码/文档查 [架构总索引](ARCHITECTURE_MAP.md)；日志分析口径详见 [帧诊断工作流](workflows/frame-diagnostics.md)，本页不再重复其参数说明。

## 统一入口

```powershell
pwsh -NoProfile -File tools/mh.ps1 handoff
pwsh -NoProfile -File tools/mh.ps1 help
pwsh -NoProfile -File tools/mh.ps1 report [-Last 3] [-Timeline] [-Session N] [-Baseline <名>] [-Json]
pwsh -NoProfile -File tools/mh.ps1 logs [-Session 1] [-AllSessions] [-Json]
pwsh -NoProfile -File tools/mh.ps1 env [-Refresh]
pwsh -NoProfile -File tools/mh.ps1 doctor
pwsh -NoProfile -File tools/mh.ps1 test -Changed [-TouchChanged]
pwsh -NoProfile -File tools/mh.ps1 test -Scripts
pwsh -NoProfile -File tools/mh.ps1 test -Core -Audio -Wgpu -Dx12 -Host
pwsh -NoProfile -File tools/mh.ps1 build [-KeepOld] [-Force] [-RefreshEnv] [-CheckReuse]
pwsh -NoProfile -File tools/mh.ps1 deliver -LocalBuild -DeliverName '<独立文件名>.exe' [-KeepExes]
pwsh -NoProfile -File tools/mh.ps1 install -RunId '<Actions运行ID>'
pwsh -NoProfile -File tools/mh.ps1 verify ...
pwsh -NoProfile -File tools/mh.ps1 gc [-Keep 2] [-WhatIf]
```

模块拆分在 `tools/mh/`：`handoff.ps1`、`logs.ps1`、`report.ps1`、`test.ps1`、`build.ps1`、`deliver.ps1`、`env.ps1`、`gc.ps1`，由 `tools/mh.psm1` 聚合加载并保留为兼容入口（入口全集见 [架构总索引](ARCHITECTURE_MAP.md) §2.6）。**子文件统一使用 `.ps1` 扩展名**：Windows PowerShell 对 `.psm1` 的 dot-source 会回落到文件关联并弹出记事本，禁止把子模块改回 `.psm1`。

### handoff —— 活体交接提取

输出 [活体交接单](HANDOFF.md) §1 快照（分支/基线、最新交付、已达成果、下一步首选、待决事项）。新对话冷启动第一条命令；快照由里程碑收尾时人工同步（见活体交接单 §5），命令本身只读不写。

### report / logs —— 一键解析（详见帧诊断工作流）

日常查实机用 `mh.ps1 report -Last 3 -Timeline`，会话级明细用 `mh.ps1 logs`；`GPU live`、`Private VM`、`gc_debt`、`evicted_*` 与图形后端已由二者原生解析，无需手工 grep `ruffle.log`。基线、窗口口径与脱敏边界的唯一详述在 [帧诊断工作流](workflows/frame-diagnostics.md)，本节不再重复参数长说明。

### test —— 分组与增量

可组合 `-Core`、`-Audio`、`-Wgpu`、`-Dx12`、`-Host`、`-Scripts`、`-All`，以及 `-Changed`。

- `-Core` 覆盖音频时不重复运行该子集；`-Dx12` 选择标为 ignored 的 `gpu_` 测试。
- 前四组调用离线 Cargo 测试；`-Host` 运行 `launcher/client/tests/` 的两个夹具；`-Scripts` 依次运行 `tools/tests/` 下三个脚本。
- `-Changed` 依据改动文件自动选择分组（例如只改 `launcher/client/` 时不跑 Cargo），避免"全量兜底"式浪费。改动路径同时收集本仓与 `../new-ruffle` 两仓的 git 状态（`Get-MhChangedPaths` 双根合并去重），Cargo 测试组在引擎仓执行，`-HostTests`/`-Scripts` 在本仓执行。
- `-TouchChanged`：程序化修改 `.rs` 后若怀疑 Cargo 复用了旧测试二进制，`test -Changed -TouchChanged` 强制刷新改动文件时间戳后再测（双仓下 `.rs` 优先在 `../new-ruffle` 解析，找不到再回退本仓），避免误读旧结果。
- `test -Scripts` 固定运行 `tools/tests/` 下的 `test-mh.ps1`、`test-frame-diagnostics.ps1`、`test-client-resources.ps1`，任一组失败即中止。

### env —— 环境注入

将 VS x64 环境、JDK 与固定 Rust/Cargo 路径注入当前进程；调用子进程不会改变父 PowerShell 环境，需要当前会话使用时先 `Import-Module ./tools/mh.psm1; Import-MhDevEnv`。缓存保存到 `build/.env-cache.json`，校验 vcvars64、java、rustup 的路径与时间戳；`-Refresh` 强制重建。为检测 VS 实例切换，缓存命中仍需查询 vswhere。

### build —— 复用判定

可复用已有直接本机构建：工作树无未提交项、提交、Rust 版本、MSVC/JDK 等工具路径、大小与时间戳及构建环境变量指纹相同，来源声明为干净且实际运行时 SHA 匹配。任一条件不满足则构建；`-Force` 禁用跳过，`-CheckReuse` 只报告判定且不编译。旧来源没有构建环境指纹时不复用；该指纹覆盖记录的工具和变量，不能证明全部依赖或工具链文件未发生变化。

**脏树复用新鲜度**：工作区有未提交改动时不要凭提交号判断可复用性，先跑 `mh.ps1 build -CheckReuse` 只看判定（复用 / 须构建）再决定是否 `-Force` 或直接构建；命令入口见上方统一入口，判定条件以上段为准。

### deliver —— 交付

对显式目标先拒绝覆盖；CMake 缓存的运行时路径、SHA、SDK、源目录和生成器均匹配且未指定 `-Clean` 时跳过显式 configure。仍执行构建与 5 项 PE 资源核验；最终复制使用不覆盖语义。默认清理旧运行时，`-KeepOldRuntimes` 保留。客户端目录中的历史交付 EXE 默认按保留策略轮转（策略见下方 `gc` 的 `-Keep` / `-PinExe`），`-KeepExes` 保留全部。**未授权交付时不要执行此命令。**

### gc —— 安全清理

清理一次性日志与临时产物，并轮转 `ruffle.log`/`host.log` 的旋转文件。交付产物的保留语义：

- `-Keep <N>`：保留最新 **N** 个**未钉选**的 `molehero-opt-*.exe`（默认 2）。
- `-PinExe <文件名>`：额外钉选指定 EXE，**不占** `-Keep` 名额，可重复指定。例如 `-Keep 1 -PinExe molehero-opt-r3-20261208.exe` 保留最新的 R6 与钉选的 R3，其余删除。
- `-KeepExes`：保留全部交付 EXE，不执行轮转。
- `-WhatIf`：只列出将删除的路径与体积，不实际删除。

`gc` 只看 `molehero-opt-*.exe`，**绝不触碰**原版游戏文件（`Client.exe`、`Client.swf`、`MultiClients.exe`、`flashplayer_sa.exe`、`pepflashplayer64_*.dll`、`客户端启动器.exe` 等）。**`%TEMP%\ruffle-pool-UJ6wZSZ6` 属于共享 Rust 缓存，任何情况下都不在清理范围内。**

## 环境变量参考

运行时变量（由宿主或用户设置；未设置时使用默认值）。位置列为 `../new-ruffle` 引擎仓内的相对路径（宿主注入项除外）。宿主协议于拆仓时统一更名：旧 `MOLEHERO_PARENT_HWND`/`MOLEHERO_PANIC_LOG`/`MOLEHERO_STRIP_CAPTURE_PATH` 与各调优开关的 `MOLEHERO_*` 旧名已废弃，引擎只认下表新名；宿主（`launcher/client/molehero_client.cpp` 的 `ChildEnv`）启动子进程时统一 drop 继承的同名变量（含旧名与 `RUST_LOG`）后注入新协议变量，避免父环境污染。

| 变量 | 默认值 | 位置 | 作用 |
|---|---|---|---|
| `RUFFLE_HOST_PARENT_HWND` | 未设置 → 独立窗口 | `desktop/src/app.rs` | 父窗口句柄数值（十进制 HWND）；宿主启动时注入，存在时以子窗口嵌入宿主并启用内嵌 panic 记录 |
| `RUFFLE_HOST_TITLE` | 未设置/空白 → `Ruffle` | `desktop/src/backends/ui.rs` | 窗口/对话框标题（trim 后非空才生效）；宿主注入「摩尔勇士」 |
| `RUFFLE_HOST_PANIC_LOG` | 未设置 → stderr | `desktop/src/main.rs` | panic 记录追加写入的文件路径（宿主指向 `…\\cache\\log\\runtime-panic.log`）；单行格式 `[ruffle-host-panic] pid=… utc_epoch_seconds=… utc=… local=… location=… message="…"`（`tools/mh/logs.ps1` 同时兼容历史 `[molehero-panic]` 前缀） |
| `RUFFLE_HOST_CAPTURE_PATH` | 未设置/空 → 不采集并回执失败 | `desktop/src/app.rs` | 条带区域捕获的输出路径（宿主注入 `panel-strip.rgba`） |
| `RUFFLE_HOST_CAPTURE_RECT` | 未设置/空 → 整幅表面 | `desktop/src/app.rs` | 捕获矩形六元组 `stageW,stageH,x,y,w,h`（舞台逻辑坐标，按表面高度缩放并钳制到表面内）；宿主注入 `990,560,990,0,194,560` |
| `RUFFLE_HEAP_STATS` | 关闭 | `desktop/src/main.rs` | 仅 `1` 或大小写不敏感 `true` 开启分配器分桶统计；其它值一律不启用，避免原子竞争污染热路径 |
| `RUFFLE_MAX_LOG_BYTES` | `16 MiB`（`0` 关闭轮转） | `desktop/src/log.rs` | 日志超过阈值时重命名为 `.1` |
| `RUFFLE_AVM2_PROFILE` | 关闭 | `core/src/avm2/profiler.rs` | `1` 或 `true` 开启 AVM2 方法级采样 |
| `RUFFLE_AVM2_PROFILE_FRAMES` | `1800` | `core/src/avm2/profiler.rs` | 采样窗口帧数；非法或 0 回落到 1800 |
| `RUFFLE_GC_BUDGET_MS` | `2.0`（有效区间 0.5–10，超出回落 2.0） | `core/src/player.rs` | 每帧维护性 GC 的时间预算 |
| `RUFFLE_BITMAP_BUDGET_MB` | `192` | `core/src/player.rs` | 位图缓存预算（MiB），内部换算为字节 |
| `RUFFLE_COLD_RESOURCE_FRAMES` | `1800` | `core/src/player.rs` | 冷资源老化帧数，超过后进入逐出候选 |
| `RUFFLE_EVICT_CPU_BITMAPS` | `600` 帧 | `core/src/bitmap/bitmap_data.rs` | GPU 权威位图的 CPU 像素拷贝冷淘汰帧数；`0` 禁用（供 A/B），其它整数覆盖阈值（小于 16 KiB 的缓冲不淘汰） |
| `RUFFLE_SOCKET_BUDGET_MS` | `2.5`（约 7% 帧预算） | `core/src/socket.rs` | 单帧 socket 排空时间预算 |
| `RUFFLE_SOCKET_MAX_ACTIONS` | `32` | `core/src/socket.rs` | 单帧 socket 排空动作上限 |
| `RUFFLE_WGPU_BLOCK_MIB` | 未设置 → `MemoryHints::MemoryUsage`（驱动调优） | `render/wgpu/src/backend.rs` | 显式启用 Manual 子分配块；取值夹在 4–64，块区间为 `max(4, N/2) MiB .. N MiB` |
| `RUFFLE_GRAPHICS_STRICT` | 关闭 | `desktop/src/gui/controller.rs` | `1` 或 `true` 时探针锁定请求的图形后端，A/B 运行失败即响亮报错而非静默回退 |
| `RUFFLE_GPU_REPORT` | 关闭 | `render/wgpu/src/backend.rs` | `1` 或 `true` 时每 1800 帧输出一次周期性 wgpu 显存报告（仅读一次环境） |
| `RUST_LOG` | 宿主固定为 `warn,ruffle=info,avm_trace=off` | `launcher/client/molehero_client.cpp` | 子进程日志级别；宿主启动时会覆盖父进程同名变量 |

> 非运行时变量（不计入上表 18 项）：`RUFFLE_PLAYERGLOBAL_ABC_PATH` 是编译期 playerglobal 产物路径，`RUFFLE_VERSION` 是安装器版本占位。

构建期变量（CMake 缓存，非运行时）：

| 变量 | 位置 | 作用 |
|---|---|---|
| `MOLEHERO_RUFFLE_EXE` | `launcher/client/CMakeLists.txt` | 待内嵌的已验证运行时 EXE 路径 |
| `MOLEHERO_RUFFLE_SHA` | 同上 | 期望运行时 SHA-256；配置期校验不一致即失败 |
| `MOLEHERO_WEBVIEW2_SDK` | 同上 | WebView2 SDK 目录（`tools/dependencies/`） |

> 新增任何环境变量必须同时更新本表与 `docs/ROUNDS.md` 对应说明；未在表中登记的行为视为未定型。

## 交付命名规范

- 格式：`molehero-opt-r<N>-<YYYYMMDD>.exe` 或 `molehero-feat-r<N>-<YYYYMMDD>.exe`（`N` 为轮次，日期为交付当天，不含时分）；裸 `deliver` 默认名为 `molehero-<commit8>-<yyyyMMdd>.exe`。
- **绝不覆盖**已有 EXE；同日多轮递增 `N`，不要用 `-1`/`-final` 之类的后缀。
- 交付后立即在 [docs/ROUNDS.md](ROUNDS.md) 登记提交、字节数、EXE SHA 与运行时 SHA（缺失字段写 `— 未留存`），并同步 [活体交接单](HANDOFF.md) §1 快照与待决事项。
- 客户端目录与 `artifacts/MoleHeroDesktop.exe` 保持一致；轮转由 `mh.ps1 gc` 负责，不手工删。

## 缓存契约

双仓共享、固定路径，不得创建平行缓存或源码副本：引擎源码仓默认 `../new-ruffle`（`Get-MhRuffleRepo` 解析，`MOLEHERO_RUFFLE_ROOT` 可覆盖），而共享 Cargo 缓存仍保留在本仓 `build/` 下由双仓共用——`CARGO_HOME`、`CARGO_TARGET_DIR` 由 `tools/mh/env.ps1` 以本仓为锚计算，绝对路径必须字节不变；禁止在引擎仓另建 `build/` 缓存目录。

| 变量 / 路径 | 值 |
|---|---|
| 引擎源码仓 | `../new-ruffle`（`MOLEHERO_RUFFLE_ROOT` 可覆盖；`mh.ps1 build`/`test` 的 Cargo 命令在此仓执行） |
| `RUSTUP_HOME` | `$env:TEMP/ruffle-pool-UJ6wZSZ6/rustup`（**共享缓存，永久保留**） |
| `CARGO_HOME` | `build/ruffle-cargo-home`（本仓，双仓共用） |
| `CARGO_TARGET_DIR` | `build/ruffle-final-fresh-check`（本仓，双仓共用） |
| Rust 工具链 | `D:/Rust/.cargo/bin` |
| 桌面 CMake 目录 | `build/desktop-de2bf33f` |
| 环境缓存 | `build/.env-cache.json` |

`build/` 为编译目录，**不做遍历、不做大小统计式排查**；需要诊断时用 `mh.ps1 doctor`。

## 统一入口矩阵（`tools/mh.ps1` 单入口）

| 目标 | 命令 | 说明 |
|---|---|---|
| 秒级冷启动 | `mh.ps1 handoff` | 分支/HEAD/交付/运行时/缓存/速查一屏输出 |
| 15 秒宿主迭代（日常 UI/宿主改动） | `mh.ps1 test -HostTests` | 三套宿主测试并行（路径守卫/导航夹具/多开协议 124 项） |
| 脚本回归 | `mh.ps1 test -Scripts` | 改 `tools/mh/` 后必跑 |
| 增量测试 | `mh.ps1 test -Changed [-TouchChanged]` | `-TouchChanged` 仅针对 `.rs` 源码 |
| 宿主增量交付（复用运行时） | `mh.ps1 deliver -RunTests` | CMake 复用自动感知嵌入资源/`CMakeLists.txt` 变化，无需手动 `-Clean` |
| 运行时迭代交付 | `mh.ps1 deliver -LocalBuild -RunTests` | 本地重编 Rust 运行时后打包 |
| 仅预览构建复用判定 | `mh.ps1 build -CheckReuse` | 只报告不编译 |
| 安全清理 | `mh.ps1 gc`（预览）/ `mh.ps1 gc -Apply` | 白名单清理、保护路径铁律，详见交接单 |
| 资源校验 | `mh.ps1 verify ...` | 比对内嵌五项资源 SHA-256 |

桌面端迭代的硬不变量与极速循环见 [桌面端迭代 SOP](workflows/desktop-iteration.md)。

CI 原生构建工作流已随引擎迁入 `../new-ruffle` 仓（其根目录 `.github/workflows/build-ruffle-native.yml`，默认仓 `lllcc666/new-ruffle`）；本仓 `mh.ps1 install` 默认从该仓拉取已验运行时，本仓的 `tools/build-ruffle-native.ps1` 包装脚本随拆仓删除。安装器支持 `-Commit <40位SHA> -ArtifactPath <目录或ZIP>`，校验仓库、提交、目标、PE 和来源哈希；`-RunId` 使用 gh 凭据下载。旧版已安装运行时的 `native-build-provenance.txt` 仍由 CMake 接受，JSON 来源优先。

## 备用构建与排障

引擎仓的 Actions 工作流（`../new-ruffle/.github/workflows/build-ruffle-native.yml`）以锁定依赖直接构建 Windows x64，上传可校验来源；无需复制源码。环境缓存不可用时先执行 `env -Refresh`，再核对 VS 2022、JDK 与固定 Rust 路径。嵌入资源或 `CMakeLists.txt` 变化时复用校验会自动重配（无需手动 `-Clean`；`-Clean` 仅作强制手段）；现有交付文件必须另取名称。日志和离线证据不足以证明游戏性能或稳定性。

## 工具目录分层

| 目录 | 内容 |
|---|---|
| `tools/mh.ps1`、`tools/mh/*.ps1` | 统一入口与按职责拆分的模块（入口全集见架构总索引 §2.6） |
| `tools/perf/` | 帧诊断汇总/对比、CPU 与内存采样、`baselines/` 基线 JSON |
| `tools/tests/` | `test-mh.ps1`、`test-frame-diagnostics.ps1`、`test-client-resources.ps1` |
| `tools/fixtures/` | 离线回归夹具（`ruffle-currentlabels-identity/`、`ruffle-event-dispatch-mutation/`、`hardlight/`） |
| `tools/audit/` | 现行校验脚本；`legacy/` 存放已完成当轮全量审计的历史 JS |
| `tools/dependencies/`、`tools/ffdec/` | 本地依赖与反编译工具，`.gitignore`，不提交 |
