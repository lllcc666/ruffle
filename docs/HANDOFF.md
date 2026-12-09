# 活体交接单（新对话 / 中断续跑第一文件）

本文件是**唯一活体状态源**：只登记当前快照、下一步与待决事项，不重复台账数字。轮次数字以 [轮次台账](ROUNDS.md) 为唯一权威，源码/文档索引见 [架构总索引](ARCHITECTURE_MAP.md)。新对话先读本文件 §1–§2，再按需深入；缺失字段一律写 `— 未留存`，严禁倒推。

## 1. 当前状态快照

- **更新时间**：2026-12-09
- **分支与基线**：molehero（R8–R9.1 代码提交 04a12d3a + 本次文档与工具链升级提交，未推送；桌面端 UI/DWM 改造本地未提交）
- **最新交付**：D:\new-molehero\Client\molehero-feat-r14-20261209.exe（29,354,496 字节，EXE SHA-256 b395f0bf…，runtime SHA a54c10a1… 复用 FEAT-R7；117 规范条序根治串位 + 末条底框硬钳 + 标题栏全域拖动 + WASAPI 后台静音开关，缓存 avatars-v7），复用既有已验运行时，见 [ROUNDS](ROUNDS.md)）
- **正式性能基线**：R6（08e828b9，molehero-opt-r6-20261208.exe）
- **已达成果**：WS 从 R7 DX12 1500–1785 MiB 降至 R9.1 701–983 MiB（首分钟破 710 MiB）；shape_cpu −80%；GPU empty −55~67 MiB；扫描空转 −98.6%
- **桌面端 UI/窗口**：已完成 `launcher/client/` 990×560 默认游戏视口（默认客户区 1056×714 DIP）、浅色系 Win11 Fluent UI 重构与 DWM 窗口阴影/圆角修复，`mh.ps1 test -HostTests` 收绿；`mh.ps1 deliver -Clean -RunTests` 已交付 `molehero-ui-r1-20261209.exe`（独立文件名，未覆盖任何已有 EXE）供实机查看；实机反馈后已完成 UI v2 精修（左导航联动左侧 Fluent 侧边面板、彻底移除底部面板/尺寸数字/日志与许可证按钮、Fluent 缓动动效、默认客户区 1278×614 DIP → 视口精确 990×560），`HostTests` 收绿；其后 FEAT-R1 原生对接 Client.swf 登录自动连接的本机 MultiClients 通道（宿主多会话托管 ≤6、路径按实例隔离、四面板真实控件），独立评审 3×P1+5×P2 缺陷全部修复，`HostTests`（含多开协议单测 51 项）与 `-Scripts` 全绿，`deliver -Clean -RunTests` 已交付 `molehero-feat-r1-20261209.exe`；实机反馈点击开始游戏后无后续界面，经 Login/FontDLL 源码定位根因为本地协议载荷缺前缀（127 应答缺 uint32 LE 长度、101 列表缺 uint8 记录数），FEAT-R2 已修复并回归测试（`HostTests` 53 项全绿），`deliver -Clean -RunTests` 已交付 `molehero-feat-r2-20261209.exe`；实机复验登录已通但功能显示未登录，经核对根因为 `MapPeerPid` 回环 TCP 端口方向反置（误查服务端行恒回退合成 PID，与会话真实 PID 永不匹配），FEAT-R3 已对调比较方向并抽纯函数回归（`HostTests` 57 项全绿），`deliver -Clean -RunTests` 已交付 `molehero-feat-r3-20261209.exe`；实机核心功能全部成功（快速逃跑已生效），据 4 项 UI/易用性反馈完成 UI v3 重构（取消双层侧栏：高频操作提升 44px 顶栏单行工具条，侧栏单层 244px，`command setSidebar` 由宿主真实缩扩窗口 ±254 DIP，收起态紧贴 990×560 零余白；多开卡片绘内联 SVG 摩尔头像按真实肤色/职业渲染并整合昵称/等级/职业/ID/连接态），`deliver -Clean -RunTests` 已交付 `molehero-feat-r4-20261209.exe`；据实机反馈再打磨（头像重绘为真实摩尔造型：大耳粉内/奶油大嘴/双高光大眼/红鼻头 ω 嘴/职业围巾；侧栏收起取消宽度过渡改瞬时布局 + 内层滑入淡入，杜绝游戏画面逐帧 resize 闪烁；按钮悬停上浮、胶囊弹性滑块、开关弹簧旋钮、Toast 弹性入场、新增按钮流光、卡片错峰入场与头像悬停放大），`deliver -Clean -RunTests` 已交付 `molehero-feat-r5-20261209.exe` 待实机验收；据实机反馈完成 UI v4 / FEAT-R6：进图后从运行中游戏实时采集左上角真实装扮头像（WIC PNG + 磁盘缓存 + 换装签名自动重采），侧栏移至右侧与宿主 240ms 四次减速滑移锁步（游戏视口恒 990×560、零重建），Fluent 动效变量统一与卡片 DOM 复用去重绘，`deliver -Clean -RunTests` 已交付 `molehero-feat-r6-20261209.exe` 待实机验收；FEAT-R7 改为原版正面装扮像：101 后发 119 将原版面板移至舞台右侧离屏裁剪区，宿主按需读回右侧条带、按 bar 精测坐标裁切并四邻域去底为透明 PNG（1200ms 触发 + 3s 看门狗 + 最多重试 3 次），`deliver -LocalBuild -Clean -RunTests` 已交付 `molehero-feat-r7-20261209.exe` 待实机验收；FEAT-R8 根治侧栏缩进闪烁（滑移期冻结视口上报 + 2px 死区 + `Scale(3)+Scale(618)` 动态高度 + 去 `SS_WHITERECT`）并把头像升级为 `shell_avatar.h` 连通域过滤紧致版（无残框/不削帽/无 Lv 遮挡，缓存 `avatars-v2`），`deliver -Clean -RunTests` 已交付 `molehero-feat-r8-20261209.exe` 待实机验收；FEAT-R9 据实机截图根治头像左侧棕竖线（连通域只留最大主体，缓存升级 `avatars-v3`）与帽顶绿边杂点，并把卡片改为 60px 头像框 + 三行文档流（Lv 胶囊移至第二行、22px 按钮组入第三行，彻底去绝对定位遮挡），`deliver -Clean -RunTests` 已交付 `molehero-feat-r9-20261209.exe` 待实机验收；FEAT-R9b 补齐 alpha 快照防污染（绿边清理多轮快照推进、柔化邻接读快照）并以新文件名 `molehero-feat-r9b-20261209.exe` 交付待实机验收；FEAT-R10 据 R9b 截图修底部领口/帽顶啃噬（分区阈值+底边仅两角种子+裁切 65×54/57，缓存 `avatars-v4`）并修复卡片图标偏位（按钮 padding/line-height 清零、SVG 14px 块级居中、相机镜头居中），`deliver -Clean -RunTests` 已交付 `molehero-feat-r10-20261209.exe` 待实机验收；FEAT-R11 头像质变升级（自标定内框根除框残留、逐行 C_bg 洪泛、纯空间连通域分离保大翅膀/法杖、真实去色溢反解泥棕毛边、内孔填充、72×56 框按宽高比自适应 contain/cover），经真图×四档 DPI 递归验证 8/8 后交付 `molehero-feat-r11-20261209.exe` 待实机验收；FEAT-R12 治本修复头像文字侵扰根因（`StripNickForPanelEcho` 置空 101 回传 nickLen、其余字节逐字节保留，快照/UI 仍显真昵称；头像预清区/连通域/硬切面统一 x_rel=96 边界），`deliver -Clean -RunTests` 已交付 `molehero-feat-r12-20261209.exe` 待实机验收；FEAT-R13 接入原版账号存储（`shell_users_store.h` 无损 JSON：BOM 容忍/原子写/pwd 合并保留，126-129 全链路打通，默认空路径安全禁用）并一次性清理 Ruffle 旧登录存档（`launcher.ini: clearedRuffleAccounts` 持久化，仅按文件名删 `mole2_login.sol` 与 `slot-*`，不读任何存档内容），头像采集加 loginState==ENTERED_MAP 门控防 1 号白板覆盖，头像改纯透明无外框，已交付 `molehero-feat-r13-20261209.exe` 待实机验收；FEAT-R14 四修：规范条序 117（CanonicalPanelPidsLocked/RearrangePayloadLocked，快照下标=全局规范序、头像直用 panelSlotIndex，杜绝登录序≠连接序串位）、末条底框硬钳（中心外扫+innerB≤barY+53）、标题栏 toast 区继承拖动、WASAPI 按 PID 静音（`shell_audio.h`，700ms 轮询，设置「仅当前窗口播放声音」默认开），已交付 `molehero-feat-r14-20261209.exe` 待实机验收
- **下一步首选**：路线 A — 排查单帧 ~43,400 KiB 纹理上传 + sock 98–173 ms 同步阻塞 + render_record 112–119 ms 纯 CPU 尖峰（或先经用户授权提交当前 R8–R9.1 里程碑）
- **待决事项**：FEAT-R14 已交付（117 规范条序 + 末条防压扁 + 标题栏拖动 + 后台静音），等待用户实机验收（多窗口头像不串位、末条不压扁、切窗声音跟随的实机确认）；暂不加用户中心/用户手册/帮助/修复；其余等待用户决定下一步是否推进路线 A 或推送分支
- **工作区**：`molehero` 领先 `origin/molehero` 10 个提交（R8–R9.1 代码 04a12d3a 与文档工具链升级已分两次本地提交，未推送）；本轮桌面端 UI/DWM 与 FEAT-R1–R14 多开/UI/运行时改造（`launcher/client/`、`tools/mh/test.ps1`、`docs/ROUNDS.md` 与本节同步）尚未提交。
- **实验链**：R7（DX12 / Vulkan+HeapStats）→ R8（77 s）→ R9（162 s）→ R9.1（145 s），实测摘要收口于 [轮次台账](ROUNDS.md) §11；R8/R9/R9.1 均为脏树构建（`source_dirty: true`），正式基线仍为 R6。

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
