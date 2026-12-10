# 活体交接单（新对话 / 中断续跑第一文件）

本文件是**唯一活体状态源**：只登记当前快照、下一步与待决事项，不重复台账数字。轮次数字以 [轮次台账](ROUNDS.md) 为唯一权威，源码/文档索引见 [架构总索引](ARCHITECTURE_MAP.md)。新对话先读本文件 §1–§2，再按需深入；缺失字段一律写 `— 未留存`，严禁倒推。

## 1. 当前状态快照

- **更新时间**：2026-12-10
- **分支与 HEAD**：`molehero` @ `ced24cf2204651927da9e76b8587c4fb7ea9937a`（FEAT-R1..R23 已本地提交、未推送；拆仓清理同批随后本地提交）；引擎仓 `../new-ruffle` @ `074dc4af6065c3eec1d9ddbd91efdb21b3c85fa6`（干净 `main`，远端 `https://github.com/lllcc666/new-ruffle`）
- **最新交付**：`D:\new-molehero\Client\molehero-feat-r24-20261210.exe`（29,525,504 字节，EXE SHA-256 `32ea9d47ce8dd8bc759d68e7cd3cbdbacb94e8d5a5a8f07882d64e49910e0d4a`，运行时 `d9421af227f83a08d1ed1ad25e9a64c8c203c45218292bedc3d8215ef58d9e90`（双仓拆分首交付；复用引擎仓 `074dc4af…` 已验运行时，共享缓存仅重编 `ruffle_desktop` 27s；RCDATA 1001–1005 与 7 帧图标逐帧校验全过，HostTests 三套件全绿（multiclients 269/0、总 PASS 331）、Desktop 单测 87/0（`host_capture_rect_tests`/`host_panic_record_tests` 全过）、CheckReuse 在本仓脏树下仍 True；未启动实机，待实机双开切号验证通用宿主协议））
- **正式性能基线**：R6（08e828b9）；其后全部轮次数字见 [轮次台账](ROUNDS.md)
- **桌面端现行功能**：Win11 Fluent UI（990×560 视口）+ 六窗口多开（同步/快速逃跑/快速组队）+ 原版正面装扮头像 GPU 条带采集与去色溢抠图 + 117 规范条序 + 126-129 对接原版 Users.json + WASAPI 后台静音 + 标题栏全域拖动 + 摩尔勇士 7 帧主题图标（任务栏/标题栏/Alt-Tab）+ 单实例防重复启动 + 侧栏相对宽缩放（收起/展开不改变游戏尺寸）+ 340px 侧栏与约 298×104px 会话大卡片（关闭键移至右上角、`.closing` 关闭中状态、后台 `省内存` 徽章）+ 后台窗口保持正常 30 FPS 与全尺寸 `MovieView` 的多层非阻塞降运存（宿主 `WM_APP+0x434` + `ProcessMemoryPriority` LOW/NORMAL 协同、运行时 `set_background_memory_mode` 系列：跳过隐藏窗口 swapchain 上屏、非阻塞 GPU 池收紧、不可见子树 `BitmapCache` 有界释放、增量 GC 债务注入（后台仍正常 30 FPS tick 保活，代码无独立 2 Hz 保活定时器）、3 秒延迟一次性工作集裁剪，切回无黑闪不卡死）+ 侧栏几何 SSOT（`shell_sidebar.h`，全态收起/展开零尺寸变化：`.side-panel{margin-left:10px}` 消除收起左跳、`wasZoomed_` 最大化还原同步、防截断 `SetWindowPosBypassClamp`）+ `SendState()` 会话级头像门控（`lastSentAvatarBySession_`/`avatarUnchanged`/`resendAvatar`，稳态 IPC 降荷 ~94–98%）+ Layer A/B 侧栏防回归离线测试
- **当前未提交改动**：FEAT-R15 多开同步加固存量 + FEAT-R16 摩尔勇士 7 帧主题图标接入（ID 1 资源、交付逐帧 SHA 校验）、单实例互斥/子进程 PID 全路径清理/冻结期视口缓存补发/后台首声爆发静音/错误会话归属/最小化恢复重发尺寸/`bgCpuSave` 退出重对齐/`WriteLog` 锁外批量刷盘/`pendingLeaderPid` 15 秒超时/`Users.json` 损坏拒覆写等 P1–P3 修复、现代摩尔勇士 Fluent UI 与微动效/特效升级（`HostTests` 多开 229 项与 `Scripts` 六组已全绿；FEAT-R17 侧栏相对宽缩放与会话卡片放大；R16/R17 交付均经 `-Clean` 强制重配，增量复用未感知时间戳保留型编辑；FEAT-R18 侧栏缩进不改变游戏窗口大小修复 C1–C6 与会话卡片人物名称完整显示；FEAT-R19 运行时后台 0 FPS 渲染/分片 GC/工作集裁剪/2 Hz 保活 + 宿主 `WM_APP+0x434` 与 EcoQoS 协同 + 340px 侧栏与 298×104px 大卡片、右上角关闭键、`.closing` 状态与 `0帧` 徽章；FEAT-R20 重载卡片 `.closing` 死锁修复（`removing`/`restarting` 分离状态机，宿主新增两字段；FEAT-R21 废除 R19/R20 后台 0 帧停循环 + `1×1 MovieView` 收缩 + 阻塞式 `device.poll(Wait)` + EcoQoS 路线，改为保持正常 30 FPS 与全尺寸 `MovieView` 的多层非阻塞降运存（运行时 `set_background_memory_mode` 系列、不可见子树 `BitmapCache` 有界释放、增量 GC 债务注入，宿主 `ProcessMemoryPriority` LOW/NORMAL、3 秒延迟一次性工作集裁剪、新后台窗首次 `ResizeChild` 回退 `vpRect_`，UI 徽章改 `省内存`），`-LocalBuild -Clean` 重编交付、HostTests 229 项全绿，待实机验证；FEAT-R22 侧栏缩放回归根治（`shell_sidebar.h` SSOT + `wasZoomed_` 还原同步 + 防截断 bypass + 纯移窗不埋 `vpForceSync_` 雷 + 移除最大化 60Hz `panelLoop` + Layer A/B 防回归测试）、`SendState()` 头像门控（`resendAvatar` 静默自愈、稳态 IPC 降荷 ~94–98%）、工作流修复（`report -Last N` 崩溃修复与 `-Timeline` 打通、`deliver.ps1` `RC_TOUCHED` 增量与 `tools/mh/` 去重），免 `-Clean` 增量交付（`RC_TOUCHED=1`）待实机验证；FEAT-R21 已实机观测 253s（exit=0、panic=0、多开切窗不卡死，WS 394.3→163.8 MiB、Private 945.6→1516.7 MiB、GPU 68.8→92.6 MiB (empty=0)、slow=11；多开省运存状态机健壮性修复已落盘并离线收绿（宿主 `shell_bgstate.h` 纯状态机：`desired/confirmed` 双态、唤醒先恢复 NORMAL 且投递失败/child 失效绝不清已确认态、压制等回执再落 LOW、95 号 250ms 按需对账 12 次上限与 child 自愈、快速切号迟到回执纠偏；跨进程 `WM_APP+0x435` 双向回执（含幂等重发均回执当前生效态）、Ruffle 启动期无锁原子挂起槽与 `main_window` 就绪补应用；`shell_multiclients.h` 全包入口 PID 升级 + `MatchesPid` 双键匹配 + cmd103 真实 PID 解析与脱敏诊断日志；`molehero_client.cpp` `WM_GETMINMAXINFO` 存量 `LONG` 类型推导修复；验证：HostTests 三套件全绿（`shell_multiclients_test` 269 passed / 0 failed）、`ruffle_desktop` 82 passed / 0 failed（`-TouchChanged`）、`MoleHeroDesktop` Release /W4 零错误零警告；已随 FEAT-R23 交付（`deliver -LocalBuild -RunTests`，见 §1 最新交付与台账 §1），待实机双开切号验证）））
- **下一步首选**：路线 A 性能排查（单帧大纹理上传 / sock 同步阻塞 / render_record CPU 尖峰），或推送分支——待用户决定（FEAT-R24 已交付未实机，待验收双仓通用宿主协议与捕获矩形）
- **待决事项**：FEAT-R22 EXE 已交付（未启动实机，待用户验收）；FEAT-R21 已完成 253s 实机观测并通过（exit=0、panic=0、多开切窗不卡死，WS 394.3→163.8 MiB、Private 945.6→1516.7 MiB、GPU 68.8→92.6 MiB (empty=0)、slow=11；侧栏缩放回归已转 R22 根治，待复验），待用户验收 R22 默认/缩放/最大化全态侧栏收起展开零尺寸变化与多开流畅度、后台保持正常 30 FPS 下切窗不黑闪，`省内存` 徽章显示与任务管理器运存/工作集回落，124/125 同步与心跳不断线（2 Hz 保活）、重载后卡片恢复可点、大卡片（约 298×104px）与右上角关闭键/`.closing` 关闭中状态表现、图标在任务栏/标题栏/Alt-Tab 显示；FEAT-R18/R16/R15 既有待验项（侧栏收起/展开游戏窗口尺寸不变、会话卡片人物名称完整显示（`原物质罗刹1` 不截断）且等级/职业同屏完整、最大化收起多开栏时游戏区域零跳变、单实例二次启动聚焦、多窗口首声静音、Fluent 微动效、换水晶/变身卡同步与 `loginState` 是否达到 1）一并待验；暂不加用户中心/用户手册/帮助/修复；FEAT-R23 EXE 已交付（`-LocalBuild -RunTests`，多开省运存状态机健壮性加固，HostTests 三套件全绿、multiclients 269/0、desktop 82/0、Release 零警告；未启动实机），待实机双开切号验证省运存状态（模式配对行 + 工作集三点采样）；FEAT-R24（拆仓双仓架构首交付，`deliver -RunTests`，多开 269/0、Desktop 87/0、PE 资源全过；未启动实机）待实机双开切号验证 `RUFFLE_HOST_*` 协议与任意捕获矩形像素等价
- **工作区**：有未提交改动（FEAT-R15–R24 累计：`launcher/client/` + `tools/mh/` + `tools/tests/` + 双仓文档同步与拆仓清理删除（Ruffle 源码目录/文件已 `git rm`，引擎唯一源码在 `../new-ruffle`，共享 Cargo 缓存仍在本仓 `build/`），见 [桌面端迭代 SOP](workflows/desktop-iteration.md)）；遵循不提前提交纪律，待实机验证后再决定是否提交

## 2. 10 秒新对话 / 中断续跑协议

1. 跑 `pwsh -NoProfile -File tools/mh.ps1 handoff`，自动提取 §1 快照（键名固定，勿改名）。
2. 读本文件与 [架构总索引](ARCHITECTURE_MAP.md)：前者定状态与下一步，后者定文件入口，禁止盲扫全仓库找代码。
3. 若需查最新实机，直接跑 `pwsh -NoProfile -File tools/mh.ps1 report -Last 3 -Timeline`；会话级明细再用 `mh.ps1 logs`，不要手工 grep `ruffle.log`。

补充：`handoff` 不可用时直接读 §1，效果等价；分析口径见 [帧诊断工作流](workflows/frame-diagnostics.md)，入口参数见 [开发指南](development.md)。

## 3. 已证伪与高风险禁区（严禁重踩）

1. **R5 手动 8M wgpu 块**：`MemoryHints::Manual` 4..8 MiB 默认 + 30 帧老化使 `render_total` 均值反升至 5.100 ms。已改为 opt-in（`MOLEHERO_WGPU_BLOCK_MIB`），默认回到驱动调优的 `MemoryUsage`；不要再设默认 Manual。
2. **R4/R5 `DynamicMap` Box 压缩**：`Box` + `reserve_exact(1)` 使分配/扩容变差、缓存局部性下降，R6 已回退紧凑布局；不要再以「省内存」为由压紧热路径容器。
3. **路线 B：换 `mimalloc` / 压 `<1M` 活堆**：R7 Vulkan+HeapStats 实测 `rust_heap 569.1→689.7 MiB`（`peak 643.4→736.7 MiB`，末点 live = 93.6% peak，回落差中位 ~70 MiB；堆桶 `32K=153.7M / 256B=102.3M / >256K=89.8M`）。活堆占比过高，换分配器或压活堆的期望收益已被实测算账否定，不作主路线。
4. **R9 `BitmapCache` 600 帧窗口 + `loaded_bitmaps` 无休眠轮转**：`evict_scans 150624→281952`、`evict_rej_shared 68170→177637`、`evicted_bitmaps 0→4`。R9.1 已改为 3600/1800 帧冷却、每帧上限 8/16、Bitmap 通道独立游标 + 60 帧休眠，扫描降至 `2239→4061`（−98.6%）；不要回退到短窗口/无休眠扫描。
5. **继续微调资产冷淘汰**：R9.1 修复三项回归后边际收益见底——第二分钟进重场景 `Private 1454.4 / WS 982.6 / GPU 194.7 MiB`，慢帧改由上传、`sock`、`render_record` 三类旧瓶颈主导。下一阶段不要再在冷淘汰参数上打转。
6. **FEAT-R19/R20 后台停渲染路线（R21 已废除）**：后台 0 帧挂起 + `MovieView 1×1` 收缩 + 阻塞式 `device.poll(Wait)` + EcoQoS 降频，实机验证切回前台卡死（且新后台窗易因跳过首次 `ResizeChild` 卡死在 `WaitingForResize`）；**严禁重回 0 帧停循环或收缩 `MovieView` 路线**，后台省运存必须保持正常 30 FPS 与全尺寸 `MovieView`（R21 多层非阻塞降运存：跳过隐藏窗 swapchain 上屏、非阻塞 GPU 池收紧严守 `age>=3` 安全延迟、不可见子树 `BitmapCache` 有界释放与 mask 豁免、增量 GC 债务注入、3 秒延迟一次性工作集裁剪、宿主 `ProcessMemoryPriority` LOW/NORMAL）。

## 4. 下一阶段高 ROI 作战清单

### 路线 A（当前首选）：慢帧三尖峰

- **单帧 ~43,400 KiB 纹理上传**：R9.1 慢帧 `16 / 16.86 ms/s` 中含重复单帧大纹理上传。排查起点：`render/wgpu/src/` 的纹理上传/去重路径（见架构总索引 §2）；验证标准：同场景 A/B 后单帧上传消失，且 `mh.ps1 report -Last 3 -Timeline` 无新增同类慢帧。
- **`sock` 同步阻塞**：R9.1 慢帧归因 `sock 785.9 ms`，单帧尖峰 98–173 ms，与 `render_record`、`avm2` 并列前三。排查起点：`core/src/socket.rs` 的单帧预算（`MOLEHERO_SOCKET_BUDGET_MS` / `MOLEHERO_SOCKET_MAX_ACTIONS`，见开发指南环境变量表）；先量化单帧动作数与解码成本，再谈调参。
- **`render_record` 纯 CPU 尖峰**：R9.1 慢帧归因 `render_record 580.7 ms`，尖峰 112–119 ms，另有 present 残差 6–11 ms。排查起点：`render/wgpu/src/lib.rs`、`backend.rs` 的记录路径与 `core/src/display_object/movie_clip.rs` 的帧维护；区分纯 CPU 记录与 present 等待，不要把残差误算为渲染记录。

### 固化与可选采样

- **固化提交（先于继续迭代）**：R8–R9.1 里程碑已由 `04a12d3a` 落地；经用户明确授权后，把当前未提交文件固化为里程碑 commit，并同步 [轮次台账](ROUNDS.md) §1 与本文件 §1；无授权不提交、不推送（见根目录铁律）。
- **可选：`32K` 活堆桶定向采样**：仅在路线 A 无头绪时用 `MOLEHERO_HEAP_STATS=1` 定向采样 `32K` 桶（R7 实测 153.7M，为第一大堆桶）；这是采样不是改造，不要直接据此换分配器（见 §3 第 3 条）。

## 5. 中断防丢更新规则

- 每完成一个里程碑（开发收口、离线测试收绿、EXE 交付、实机复盘任一节点），在结束本回合前**必须**更新本文件 §1 快照与「待决事项」：更新时间、最新交付、已达成果、下一步首选四项至少同步实际变化。
- 交付同时在 [轮次台账](ROUNDS.md) 登记提交、字节、EXE SHA 与运行时 SHA；缺失字段写 `— 未留存`，不得倒推（见 `AGENTS.md`）。
- 程序化改 `.rs` 后若怀疑 Cargo 复用旧测试二进制，测试命令加 `-TouchChanged`；改 `tools/mh/` 后必跑 `mh.ps1 test -Scripts`。细则见 [开发指南](development.md)。
- 若任务中途被中断：下一个对话跑 `mh.ps1 handoff` 后以 §1 为准继续，不要凭记忆重做已完成里程碑。本节成本约 30 秒，换取下个对话近乎无损衔接。

---

相关入口：[架构总索引](ARCHITECTURE_MAP.md) · [轮次台账](ROUNDS.md) · [开发指南](development.md) · [帧诊断工作流](workflows/frame-diagnostics.md) · [项目维护规范](../AGENTS.md)
