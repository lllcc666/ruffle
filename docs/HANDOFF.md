# 活体交接单（新对话 / 中断续跑第一文件）

本文件是**唯一活体状态源**：只登记当前快照、下一步与待决事项，不重复台账数字。轮次数字以 [轮次台账](ROUNDS.md) 为唯一权威，源码/文档索引见 [架构总索引](ARCHITECTURE_MAP.md)。新对话先读本文件 §1–§2，再按需深入；缺失字段一律写 `— 未留存`，严禁倒推。

## 1. 当前状态快照

- **更新时间**：2026-12-10
- **分支与 HEAD**：`molehero` @ `f49c5374`（FEAT-R1..R14 基线已本地提交，未推送）
- **最新交付**：`D:\new-molehero\Client\molehero-feat-r14-20261209.exe`（29,354,496 字节，EXE SHA-256 `b395f0bf…`，运行时 `a54c10a1…` 复用 FEAT-R7）
- **正式性能基线**：R6（08e828b9）；其后全部轮次数字见 [轮次台账](ROUNDS.md)
- **桌面端现行功能**：Win11 Fluent UI（990×560 视口）+ 六窗口多开（同步/快速逃跑/快速组队）+ 原版正面装扮头像 GPU 条带采集与去色溢抠图 + 117 规范条序 + 126-129 对接原版 Users.json + WASAPI 后台静音 + 标题栏全域拖动
- **下一步首选**：路线 A 性能排查（单帧大纹理上传 / sock 同步阻塞 / render_record CPU 尖峰），或推送分支——待用户决定
- **待决事项**：FEAT-R14 待实机验收；暂不加用户中心/用户手册/帮助/修复
- **工作区**：干净（第二笔工作流/文档提效提交进行中，见 [桌面端迭代 SOP](workflows/desktop-iteration.md)）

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

## 4. 下一阶段高 ROI 作战清单

### 路线 A（当前首选）：慢帧三尖峰

- **单帧 ~43,400 KiB 纹理上传**：R9.1 慢帧 `16 / 16.86 ms/s` 中含重复单帧大纹理上传。排查起点：`render/wgpu/src/` 的纹理上传/去重路径（见架构总索引 §2）；验证标准：同场景 A/B 后单帧上传消失，且 `mh.ps1 report -Last 3 -Timeline` 无新增同类慢帧。
- **`sock` 同步阻塞**：R9.1 慢帧归因 `sock 785.9 ms`，单帧尖峰 98–173 ms，与 `render_record`、`avm2` 并列前三。排查起点：`core/src/socket.rs` 的单帧预算（`MOLEHERO_SOCKET_BUDGET_MS` / `MOLEHERO_SOCKET_MAX_ACTIONS`，见开发指南环境变量表）；先量化单帧动作数与解码成本，再谈调参。
- **`render_record` 纯 CPU 尖峰**：R9.1 慢帧归因 `render_record 580.7 ms`，尖峰 112–119 ms，另有 present 残差 6–11 ms。排查起点：`render/wgpu/src/lib.rs`、`backend.rs` 的记录路径与 `core/src/display_object/movie_clip.rs` 的帧维护；区分纯 CPU 记录与 present 等待，不要把残差误算为渲染记录。

### 固化与可选采样

- **固化提交（先于继续迭代）**：经用户明确授权后，把当前未提交文件固化为 R8–R9.1 里程碑 commit，并同步 [轮次台账](ROUNDS.md) §1 与本文件 §1；无授权不提交、不推送（见根目录铁律）。
- **可选：`32K` 活堆桶定向采样**：仅在路线 A 无头绪时用 `MOLEHERO_HEAP_STATS=1` 定向采样 `32K` 桶（R7 实测 153.7M，为第一大堆桶）；这是采样不是改造，不要直接据此换分配器（见 §3 第 3 条）。

## 5. 中断防丢更新规则

- 每完成一个里程碑（开发收口、离线测试收绿、EXE 交付、实机复盘任一节点），在结束本回合前**必须**更新本文件 §1 快照与「待决事项」：更新时间、最新交付、已达成果、下一步首选四项至少同步实际变化。
- 交付同时在 [轮次台账](ROUNDS.md) 登记提交、字节、EXE SHA 与运行时 SHA；缺失字段写 `— 未留存`，不得倒推（见 `AGENTS.md`）。
- 程序化改 `.rs` 后若怀疑 Cargo 复用旧测试二进制，测试命令加 `-TouchChanged`；改 `tools/mh/` 后必跑 `mh.ps1 test -Scripts`。细则见 [开发指南](development.md)。
- 若任务中途被中断：下一个对话跑 `mh.ps1 handoff` 后以 §1 为准继续，不要凭记忆重做已完成里程碑。本节成本约 30 秒，换取下个对话近乎无损衔接。

---

相关入口：[架构总索引](ARCHITECTURE_MAP.md) · [轮次台账](ROUNDS.md) · [开发指南](development.md) · [帧诊断工作流](workflows/frame-diagnostics.md) · [项目维护规范](../AGENTS.md)
