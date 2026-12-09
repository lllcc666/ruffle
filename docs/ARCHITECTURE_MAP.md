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

路径均相对仓库根目录。先按组定位文件，再看关键符号；组内文件互有交叉时以首要组为准。

### 2.1 宿主启动与图形后端选择

- `launcher/client/shell_paths.h` — `--graphics auto` 解析与透传、宿主路径（`shell_paths_test` 覆盖）
- `launcher/client/molehero_client.cpp` — C++20 WebView2 宿主启动；固定 `RUST_LOG`，内嵌运行时/页面/许可证
- `desktop/src/gui/controller.rs` — 桌面 GUI 控制与图形后端选择衔接
- `render/wgpu/src/clap.rs` — `--graphics` 参数解析：Vulkan 优先，全链路回退 DX12/GL

### 2.2 内存观测、堆统计与日志台账

- `desktop/src/main.rs` — `MOLEHERO_HEAP_STATS` 门控（`TrackingAllocator` 默认关）、panic 日志、父窗口句柄
- `desktop/src/backends/ui.rs` — 桌面后端 UI 与观测出口
- `core/src/player.rs` — GC/位图预算与内存样本来源（与 2.5 共用，改预算先看这里）
- `render/wgpu/src/live.rs` — `GpuLiveBreakdown` / `GpuLiveLine`、`PrivateVmBreakdown` 诊断字段
- `render/src/backend.rs` — 渲染后端接口与显存提示（`MemoryHints`）

### 2.3 GPU 池、纹理与网格

- `render/wgpu/src/lib.rs` — wgpu 后端入口、`render_record` 记录路径
- `render/wgpu/src/backend.rs` — 显存块策略（`MOLEHERO_WGPU_BLOCK_MIB`，Manual 仅 opt-in）
- `render/wgpu/src/buffer_pool.rs` — buffer 池（Vulkan 专属空闲纹理池在这里演进）
- `render/wgpu/src/descriptors.rs` — 描述符与纹理绑定；单帧大纹理上传排查从这里与 `lib.rs` 入手
- `render/wgpu/src/mesh.rs` — 网格生成（`shape_cpu` 成本来源）

### 2.4 CPU 资产与冷淘汰

- `core/src/display_object.rs` — DisplayObject 资产总根
- `core/src/display_object/graphic.rs` — `GraphicShared` 懒解析（冷路径丢弃已解析态 AST）
- `core/src/display_object/morph_shape.rs` — `MorphShapeShared.frames` 有界 LRU（上限 32）
- `core/src/bitmap/bitmap_data.rs` — BitmapData 冷 CPU 像素（`overwrite_cpu_pixels_from_gpu`、`touch_cpu_pixels`）
- `core/src/library.rs` — `loaded_bitmaps` 与 `evict_cold_resources_step`：Graphic/Bitmap 双通道游标与休眠
- `core/src/character.rs` — 角色资产
- `core/src/tessellation_cache.rs` — 细分缓存（`RETESSELLATION_CACHE_SIZE`）

### 2.5 AVM2 / GC / 帧维护

- `core/src/player.rs` — 帧维护：`MOLEHERO_GC_BUDGET_MS`、`MOLEHERO_BITMAP_BUDGET_MB`、冷资源帧（与 2.2 共用）
- `core/src/avm2/verify.rs` — `VerifiedMethodInfo`（含 `shrink_to_fit`）
- `core/src/avm2/object/dictionary_object.rs` — `DictionaryObject` 弱键死条目物理删除
- `core/src/display_object/movie_clip.rs` — MovieClip 帧维护、`queued_tags` 空桶释放、BitmapCache 登记衔接

### 2.6 工具链脚本入口

- `tools/mh.ps1` — 统一入口（`handoff` / `logs` / `report` / `test` / `build` / `deliver` / `env` / `gc`），保留为兼容入口
- `tools/mh/handoff.ps1` — 活体交接单提取：输出 `docs/HANDOFF.md` §1 快照键值
- `tools/mh/logs.ps1` — 会话级日志解析（`GPU live`、`Private VM`、`gc_debt`、`evicted_*`、图形后端原生解析）
- `tools/mh/report.ps1` — 一键跨轮报告（`-Last` / `-Timeline` / `-Session` / `-Baseline` / `-Json`）
- `tools/mh/test.ps1` — 分组与增量测试（`-Changed` 可加 `-TouchChanged`；`-Scripts` 跑脚本回归）
- `tools/mh/build.ps1` — 本机构建与复用判定（`-CheckReuse` 只报告不编译）
- `tools/mh/deliver.ps1` — 独立文件名交付（`-LocalBuild -DeliverName -RunTests`），绝不覆盖已有 EXE
- `tools/mh/env.ps1` — 开发环境注入（VS x64、JDK、固定 Rust/Cargo 路径）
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

- 程序化改 `.rs` 后若怀疑 Cargo 复用了旧测试二进制，`test -Changed` 加 `-TouchChanged`；改 `tools/mh/` 后必跑 `test -Scripts`。
- 脏树怀疑复用时先 `build -CheckReuse` 看判定，不要凭提交号判断；参数细则见 [开发指南](development.md)。

## 4. 事实源优先级与维护

- **数字**只认 [轮次台账](ROUNDS.md)；**当前状态/下一步**只认 [活体交接单](HANDOFF.md) §1；冲突时按此优先级，不在索引里另行登记新数字。
- 本文件只在新增/移动热点文件或新增文档时更新对应行；新增文档必须同时补 §1 分层一行，避免新对话再次盲扫。
- 缺失字段一律写 `— 未留存`（见根目录铁律与轮次台账登记规则），不得由本索引倒推。
