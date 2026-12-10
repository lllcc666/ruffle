# 架构与文档总索引（找代码 / 找文档先读本文件）

本文件只做**索引**，不登记新的实测数字：新对话先读 [活体交接单](HANDOFF.md) 定状态，再用本文件定入口。数字以 [轮次台账](ROUNDS.md) 为唯一权威，当前状态以活体交接单 §1 为准，命令参数以 [开发指南](development.md) 与 [帧诊断工作流](workflows/frame-diagnostics.md) 为详述。

## 1. 文档导航总表（16 份）

| 文件 | 层级 | 什么时候读 |
|---|---|---|
| [HANDOFF.md](HANDOFF.md) | 现行权威 | 新对话/中断续跑第一文件：当前快照、下一步、已证伪禁区 |
| [ARCHITECTURE_MAP.md](ARCHITECTURE_MAP.md) | 现行权威 | 本文件：文档分层 + 热点源码速查；找文件先查这里 |
| [ROUNDS.md](ROUNDS.md) | 现行权威 | 查 R1–R9.1 轮次、SHA、实测指标与回退教训（数字唯一权威） |
| [development.md](development.md) | 现行权威 | 日常命令入口、环境变量、缓存契约、交付命名 |
| [runtime-compatibility.md](runtime-compatibility.md) | 现行权威 | 运行时兼容边界与证据范围 |
| [workflows/frame-diagnostics.md](workflows/frame-diagnostics.md) | 现行权威 | 帧诊断口径与跨轮报告方法（`report`/`logs` 详述） |
| [desktop-webview2-client.md](desktop-webview2-client.md) | 专题参考 | 宿主/WebView2 客户端专题细节时读 |
| [engineering-review.md](engineering-review.md) | 专题参考 | 工程审查背景与决策溯源时读 |
| [upstream/avm2-verifying-optimizing.md](upstream/avm2-verifying-optimizing.md) | 专题参考 | AVM2 验证/优化专题时读 |
| [upstream/fuzzing.md](upstream/fuzzing.md) | 专题参考 | Fuzzing 专题时读 |
| [archive/README.md](archive/README.md) | 历史归档 | 追溯归档文档总览时读，不作现行规范 |
| [archive/ab-verification.md](archive/ab-verification.md) | 历史归档 | 追溯旧 A/B 验证记录时读 |
| [archive/module-compatibility-review.md](archive/module-compatibility-review.md) | 历史归档 | 追溯模块兼容审查历史时读 |
| [archive/native-single-exe-packaging.md](archive/native-single-exe-packaging.md) | 历史归档 | 追溯原生单 EXE 打包历史时读 |
| [archive/webview2-packaging.md](archive/webview2-packaging.md) | 历史归档 | 追溯 WebView2 打包历史时读 |
| [archive/2026-12/runtime-compatibility-history-2026-12-05.md](archive/2026-12/runtime-compatibility-history-2026-12-05.md) | 历史归档 | 追溯 2026-12-05 兼容基线历史时读 |

注：`docs/as3-reference/` 与 `docs/audit-data/` 为本地未提交参考（gitignore，见根目录铁律），不计入上表 16 份；需要时定向查对应目录，不要当作现行规范。

## 2. 核心热点源码速查表

路径约定：**无前缀路径相对本仓（MoleHero）根目录；引擎仓路径一律以 `../new-ruffle/` 为前缀**，如 `../new-ruffle/core/src/player.rs`（引擎仓默认同级位置，可用 `MOLEHERO_RUFFLE_ROOT` 覆盖）。先按组定位文件，再看关键符号；组内文件互有交叉时以首要组为准。引擎侧环境开关已统一更名：宿主协议为 `RUFFLE_HOST_*`（父窗口/标题/panic 日志/条带捕获路径与矩形，见开发指南环境变量表），调优诊断开关为 `RUFFLE_*`，旧 `MOLEHERO_*` 引擎侧旧名废弃（宿主侧 `MOLEHERO_GRAPHICS` 与 CMake 构建期 `MOLEHERO_*` 不变）；panic 单行日志新格式 `[ruffle-host-panic]`，历史 `[molehero-panic]` 仍兼容解析；宿主协议消息号 `WM_APP+0x431..0x435` 不变。共享 Cargo 缓存（`build/ruffle-cargo-home`、`build/ruffle-final-fresh-check`）仍保留在本仓 `build/` 下由双仓共用。

### 2.1 桌面宿主（`launcher/client/`）与图形后端选择

| 文件 | 职责 |
|---|---|
| `molehero_client.cpp` | C++20 WebView2 宿主：窗口/会话/输入、子进程启动、头像采集管线、WASAPI 静音同步、全部定时器（95 省运存对账 / 97 音频 / 98 头像 / 99 侧栏）、后台降运存模式消息 `WM_APP+0x434`（`kSetBackgroundMode`，后台保持正常 30 FPS）+ 回执 `WM_APP+0x435`（`kBackgroundModeApplied`，`wParam=pid`、`lParam=已应用模式`，含幂等重发回执）与 `ProcessMemoryPriority` 协同（`ApplyProcessMemoryPriority` 经 `SetProcessInformation` 设 `MEMORY_PRIORITY_LOW`/`MEMORY_PRIORITY_NORMAL`；`ApplyBgCpuState` 唯一收口：先唤醒再显示、挂载/切换/移除均同步；侧栏几何经 `shell_sidebar.h` 纯函数与 `wasZoomed_`/防截断 bypass 同步；`SendState()` 会话级头像门控（`lastSentAvatarBySession_` + `avatarUnchanged` + 静默 `resendAvatar`，`SendJson` 成功后才提交缓存）） |
| `shell_paths.h` | 路径隔离与 `--graphics auto` 解析透传（`shell_paths_test` 覆盖） |
| `shell_navigation.h` | 导航守卫：一次性首屏 `NavigateToString` 与消息 origin 白名单 |
| `shell_viewport.h` | 视口与 DPR 换算、离线夹具共用解析 |
| `shell_sidebar.h` | 侧栏几何唯一真源：`kSidebarDeltaW/kExpandedClientW/kCollapsedClientW`（1350−1010=340 静态断言）、`RectWithinDeadZone`、`ComputeSidebarTransition`/`ComputeRestoreFromZoomTarget` 纯函数（宿主与导航夹具共用；`wasZoomed_` 最大化还原同步与防截断 `SetWindowPosBypassClamp` 在宿主内） |
| `shell_multiclients.h` | 本机 MultiClients TCP 协议服务端（127.0.0.1，10 字节帧头）：会话状态、规范条序 117、101 置空昵称回传、面板移屏、124/125 同步统计与最近载荷补发、112–114 后台冻结去重唤醒、脱敏诊断日志 `multiclients.log` |
| `shell_avatar.h` | 右侧条带头像处理：几何自标定、逐行底色洪泛、空间连通域、线性去色溢、x_rel=96 三层防线、末条底框硬钳 |
| `shell_users_store.h` | 原版 `%APPDATA%\RecMoleHero\Users.json` 无损 JSON 存储（原子写、BOM 容忍、pwd 合并保留）+ 一次性旧登录存档清理 |
| `shell_audio.h` | WASAPI 按子进程 PID 静音：仅当前活动窗口发声，后台窗口自动静音 |
| `shell_bgstate.h` | 后台省运存状态机纯逻辑：期望/已确认双态、发送记录、回执折叠、有界重试对账（宿主与 `shell_multiclients_test` 共用） |
| `ui/index.html` | 内嵌 Fluent UI（990×560 视口、侧栏滑移、设置面板含「仅当前窗口播放声音」开关） |
| `assets/molehero.ico` | 摩尔勇士 7 帧主题图标（16–256 PNG-in-ICO、ID 1）：经 `client_embedded.rc` 以 `1 ICON` 内嵌，窗口类加载大/小图标供任务栏/标题栏/Alt-Tab；交付时逐帧 SHA-256 校验 |
| `tests/` | 三套离线夹具：`shell_paths_test`、`webview2_navigation_fixture`（含 Layer A 全 DPI/窗宽侧栏几何属性测试 + Layer B 真实 WebView2 侧栏收起/展开端到端像素一致测试，含 R1-a 还原格与逐边 ≤1px 断言）、`shell_multiclients_test`（269 项协议/头像/账号存储/省运存状态机断言，多开套件运行时通过） |
- `../new-ruffle/desktop/src/gui/controller.rs` — 桌面 GUI 控制与图形后端选择衔接
- `../new-ruffle/render/wgpu/src/clap.rs` — `--graphics` 参数解析：Vulkan 优先，全链路回退 DX12/GL

**Ruffle 按需条带捕获桥**（宿主 `WM_APP+0x431` 请求改窗尺寸 / `+0x432` 请求捕获右侧 194×560 条带 / `+0x433` 捕获完成回执）：
- `../new-ruffle/render/wgpu/src/target.rs` — 区域捕获目标与回调
- `../new-ruffle/render/wgpu/src/backend.rs` — Vulkan/DX12 后端区捕获分发
- `../new-ruffle/desktop/src/gui/movie.rs` — GUI 侧条带捕获受理
- `../new-ruffle/desktop/src/custom_event.rs` — `HostCaptureRightStrip` 事件定义
- `../new-ruffle/desktop/src/app.rs` — `with_msg_hook` 父窗口校验与事件转发、捕获实现

**后台降运存桥（R21：保持正常 30 FPS 与全尺寸 `MovieView`，仅非阻塞降运存）**（宿主 `WM_APP+0x434`：`wParam=1` 后台模式（正常 30 FPS，仅跳过隐藏窗口 swapchain 上屏）+ 运存回收、`0` 前台恢复；宿主 `ApplyBgCpuState` 经 `SetProcessInformation` 动态 `ProcessMemoryPriority`（`MEMORY_PRIORITY_LOW`/`MEMORY_PRIORITY_NORMAL`）协同，112/113 冗余同步。R19 的后台 0 FPS / 1×1 `MovieView` / 阻塞 `poll(Wait)` / EcoQoS 路线已废除，见交接单 §3 第 6 条；其后健壮性加固：`WM_APP+0x435` 双向回执（幂等重发均回执当前生效态）、Ruffle 启动期无锁原子挂起槽 + `main_window` 就绪补应用、宿主 `shell_bgstate.h` 纯状态机（唤醒先恢复 NORMAL 且投递失败/child 失效绝不清已确认态、压制等回执再落 LOW）+ 95 号 250ms 有界对账（12 次上限）与 child 自愈、快速切号迟到回执立即纠偏）：
- `../new-ruffle/render/wgpu/src/backend.rs` — `RenderBackend::set_background_memory_mode`：非阻塞 GPU 池收紧（严守 `age>=3` 安全延迟，禁止阻塞式 `device.poll(Wait)`）
- `../new-ruffle/core/src/player.rs` — `Player::set_background_memory_mode`：温和增量 GC 债务注入，后台仍正常 tick，socket/定时器保活防 124/125/心跳掉线；前台恢复无黑闪
- `../new-ruffle/core/src/display_object.rs` — `DisplayObject::evict_background_invisible_bitmap_cache`：后台不可见子树 `BitmapCache` 有界释放与 mask 豁免
- `../new-ruffle/desktop/src/gui/controller.rs` — `GuiController::set_background_memory_mode`：桌面侧降运存模式衔接（全尺寸 `MovieView`，不收缩至 1×1）
- `../new-ruffle/desktop/src/app.rs` — `bg_ws_trim_at`：进入后台 3 秒延迟一次性工作集裁剪（`trim_process_working_set` 经 `SetProcessWorkingSetSizeEx`）
- `../new-ruffle/desktop/src/app.rs` — 0x435 回执与启动期缓冲：`HostBackground` 每次处理（含幂等重发）均回执当前生效态（经 `GetParent(viewport)` 发往宿主主窗口，`wParam=pid`、`lParam=模式`）；`main_window` 未就绪时期望态存入无锁原子挂起槽，就绪后补应用，杜绝静默丢消息
- `launcher/client/molehero_client.cpp` — `ApplyProcessMemoryPriority`：宿主 `ProcessMemoryPriority` LOW/NORMAL（`MEMORY_PRIORITY_LOW`/`MEMORY_PRIORITY_NORMAL`），不降 CPU 优先级、不降频
- 单测规模：`core 214`、`wgpu 62+2i`、`desktop 87`、`multiclients 269`（引擎仓 `../new-ruffle`）

**本机 MultiClients TCP 协议速查**（服务端 = 宿主 `shell_multiclients.h`，面向原版 Client.swf / Login.swf）：

| 命令 | 方向 | 含义 |
|---|---|---|
| 100 | 面板→宿主 | GetPid：分配会话 PID |
| 101 | 面板↔宿主 | GetUserInfoList：回传在线角色表（昵称置空防右对齐侵入，快照保留真昵称） |
| 102 | 面板→宿主 | SendUserInfo：上报本角色信息并广播 101+117 |
| 104 | 宿主→面板 | RemoveClosedClient：角色掉线通知，随后广播 117 |
| 117 | 宿主→面板 | RearrangeClientList：`uint8 count + count×uint32 LE pid` 规范条序 |
| 119 | 宿主→面板 | PanelToRight：将原版面板移至离屏裁剪区供头像采集 |
| 112 | 宿主→面板 | Activate：窗口恢复活动（bgCpuSave 时仅状态变化才发，去重防洪泛） |
| 113 | 宿主→面板 | Deactivate：非活动窗口冻结（单连接/无活动窗口时宿主必唤醒 112） |
| 114 | 面板→宿主 | RestoredFromDeactivate：面板自恢复通知，宿主清除冻结标记 |
| 118 | 宿主→面板 | SetPanelToLeft：面板移左命令号（与 119 对称，枚举预留） |
| 120 | 面板→宿主 | SignTeam：队长建队请求 |
| 121 | 宿主→面板 | JoinTeam：通知队员入队（载荷为队长 userID） |
| 122 | 面板→宿主 | InviteTeamMember：命令号（枚举预留） |
| 123 | 宿主→面板 | FastEscape：快速逃跑（载荷为目标 userID） |
| 124 | 面板→宿主 | TeamChangeAttr：换水晶同步（线载荷 12B：u32 teamID + u32 crystalID + wind/earth/water/fire 各 u8，加 10B 帧头共 22B），宿主按设置向其他窗口逐字节透传并统计/缓存最近载荷供补发 |
| 125 | 面板→宿主 | TeamUseChangeCard：变身卡同步（8 字节 teamID+cardID，cardID=100 为取消变身） |
| 126 | 面板→宿主 | SaveSharedObjects：整表保存 Users.json |
| 127 | 面板→宿主 | GetSharedObjects：读取 Users.json（uint32 LE 长度 + UTF-8） |
| 128 | 面板→宿主 | SaveSingleSharedObjects：单条 upsert（保留旧 pwd） |
| 129 | 面板→宿主 | RemoveSingleSharedObjects：按 userID 删除单条 |
| 130 | 面板→宿主 | SetQuickLoginServerId：命令号（枚举预留） |
| 131 | 宿主→面板 | ProtocolVersion：协议版本 2（uint32 LE） |


### 2.2 内存观测、堆统计与日志台账

- `../new-ruffle/desktop/src/main.rs` — `RUFFLE_HEAP_STATS` 门控（`TrackingAllocator` 默认关）、`[ruffle-host-panic]` 日志（`RUFFLE_HOST_PANIC_LOG`）、`RUFFLE_HOST_PARENT_HWND` 父窗口句柄
- `../new-ruffle/desktop/src/backends/ui.rs` — 桌面后端 UI 与观测出口（`RUFFLE_HOST_TITLE` 标题注入）
- `../new-ruffle/core/src/player.rs` — GC/位图预算与内存样本来源（与 2.5 共用，改预算先看这里；开关见 `RUFFLE_GC_BUDGET_MS`/`RUFFLE_BITMAP_BUDGET_MB`/`RUFFLE_COLD_RESOURCE_FRAMES`）
- `../new-ruffle/render/wgpu/src/live.rs` — `GpuLiveBreakdown` / `GpuLiveLine`、`PrivateVmBreakdown` 诊断字段（周期报告开关 `RUFFLE_GPU_REPORT`）
- `../new-ruffle/render/src/backend.rs` — 渲染后端接口与显存提示（`MemoryHints`）

### 2.3 GPU 池、纹理与网格

- `../new-ruffle/render/wgpu/src/lib.rs` — wgpu 后端入口、`render_record` 记录路径
- `../new-ruffle/render/wgpu/src/backend.rs` — 显存块策略（`RUFFLE_WGPU_BLOCK_MIB`，Manual 仅 opt-in）
- `../new-ruffle/render/wgpu/src/buffer_pool.rs` — buffer 池（Vulkan 专属空闲纹理池在这里演进）
- `../new-ruffle/render/wgpu/src/descriptors.rs` — 描述符与纹理绑定；单帧大纹理上传排查从这里与 `lib.rs` 入手
- `../new-ruffle/render/wgpu/src/mesh.rs` — 网格生成（`shape_cpu` 成本来源）

### 2.4 CPU 资产与冷淘汰

- `../new-ruffle/core/src/display_object.rs` — DisplayObject 资产总根
- `../new-ruffle/core/src/display_object/graphic.rs` — `GraphicShared` 懒解析（冷路径丢弃已解析态 AST）
- `../new-ruffle/core/src/display_object/morph_shape.rs` — `MorphShapeShared.frames` 有界 LRU（上限 32）
- `../new-ruffle/core/src/bitmap/bitmap_data.rs` — BitmapData 冷 CPU 像素（`overwrite_cpu_pixels_from_gpu`、`touch_cpu_pixels`；冷淘汰阈值开关 `RUFFLE_EVICT_CPU_BITMAPS`）
- `../new-ruffle/core/src/library.rs` — `loaded_bitmaps` 与 `evict_cold_resources_step`：Graphic/Bitmap 双通道游标与休眠
- `../new-ruffle/core/src/character.rs` — 角色资产
- `../new-ruffle/core/src/tessellation_cache.rs` — 细分缓存（`RETESSELLATION_CACHE_SIZE`）

### 2.5 AVM2 / GC / 帧维护

- `../new-ruffle/core/src/player.rs` — 帧维护：`RUFFLE_GC_BUDGET_MS`、`RUFFLE_BITMAP_BUDGET_MB`、冷资源帧（与 2.2 共用）
- `../new-ruffle/core/src/avm2/verify.rs` — `VerifiedMethodInfo`（含 `shrink_to_fit`）
- `../new-ruffle/core/src/avm2/object/dictionary_object.rs` — `DictionaryObject` 弱键死条目物理删除
- `../new-ruffle/core/src/display_object/movie_clip.rs` — MovieClip 帧维护、`queued_tags` 空桶释放、BitmapCache 登记衔接

### 2.6 工具链脚本入口

- `tools/mh.ps1` — 统一入口（`handoff` / `logs` / `report` / `test` / `build` / `deliver` / `env` / `gc`），保留为兼容入口
- `tools/mh/handoff.ps1` — 活体交接单提取：输出 `docs/HANDOFF.md` §1 快照键值
- `tools/mh/logs.ps1` — 会话级日志解析（`GPU live`、`Private VM`、`gc_debt`、`evicted_*`、图形后端原生解析）
- `tools/mh/report.ps1` — 一键跨轮报告（`-Last` / `-Timeline` / `-Session` / `-Baseline` / `-Json`）
- `tools/mh/test.ps1` — 分组与增量测试（`-Changed` 可加 `-TouchChanged`；`-Scripts` 跑脚本回归）
- `tools/mh/build.ps1` — 本机构建与复用判定（`-CheckReuse` 只报告不编译）；`Invoke-MhLocalBuild` 在 `../new-ruffle` 编译、复用判定只看引擎仓 commit/dirty，`provenance.json` 双仓记录
- `tools/mh/deliver.ps1` — 独立文件名交付（`-LocalBuild -DeliverName -RunTests`），绝不覆盖已有 EXE；6 输入 `RC_TOUCHED` 增量机制：嵌入资源变更自动感知，免 `-Clean` 增量交付逐帧校验（含 1003 新 UI）
- `tools/mh/env.ps1` — 开发环境注入（VS x64、JDK、固定 Rust/Cargo 路径；共用 `Get-MhProp`/`Get-MhVsInstallPath` 供各 mh 子脚本去重复用）；`Get-MhRuffleRepo` 解析引擎仓 `../new-ruffle`（`MOLEHERO_RUFFLE_ROOT` 可覆盖）
- `tools/mh/gc.ps1` — 安全清理与交付 EXE 轮转（`-Keep` / `-PinExe`，绝不触碰原版游戏文件）
- `tools/tests/test-mh.ps1` — 工具链脚本回归（另有 `test-frame-diagnostics.ps1`、`test-client-resources.ps1`）

## 3. 常用高提效命令速查卡

```powershell
pwsh -NoProfile -File tools/mh.ps1 handoff
pwsh -NoProfile -File tools/mh.ps1 report -Last 3 -Timeline
pwsh -NoProfile -File tools/mh.ps1 logs
pwsh -NoProfile -File tools/mh.ps1 test -Changed [-TouchChanged]
pwsh -NoProfile -File tools/mh.ps1 test -Scripts
pwsh -NoProfile -File tools/mh.ps1 build -CheckReuse
pwsh -NoProfile -File tools/mh.ps1 deliver -LocalBuild -DeliverName 'molehero-opt-r<N>-<YYYYMMDD>.exe' -RunTests
```

- 程序化改 `.rs` 后若怀疑 Cargo 复用了旧测试二进制，`test -Changed` 加 `-TouchChanged`（双仓下优先在 `../new-ruffle` 解析 `.rs` 路径）；改 `tools/mh/` 后必跑 `test -Scripts`。
- 脏树怀疑复用时先 `build -CheckReuse` 看判定，不要凭提交号判断；参数细则见 [开发指南](development.md)。

## 4. 事实源优先级与维护

- **数字**只认 [轮次台账](ROUNDS.md)；**当前状态/下一步**只认 [活体交接单](HANDOFF.md) §1；冲突时按此优先级，不在索引里另行登记新数字。
- 本文件只在新增/移动热点文件或新增文档时更新对应行；新增文档必须同时补 §1 分层一行，避免新对话再次盲扫。
- 缺失字段一律写 `— 未留存`（见根目录铁律与轮次台账登记规则），不得由本索引倒推。
