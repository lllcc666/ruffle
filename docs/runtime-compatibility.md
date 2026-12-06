# Ruffle 运行时兼容跟踪

> **上游基线**：Ruffle Desktop `v0.8.0`（`cd4cb8f45f144d5a9209f496ee09b60ad136b5b3`）  
> **工作区待交付**：原 28 份补丁（含新增 `#25–#28`）已按子系统无损合并为 **6 份有序补丁**（源码目录树哈希 `4b6654cc...` 100% 一致），本地 `ruffle_core`、`ruffle_render_wgpu` 编译检查与 24 项单元测试、HardLight Naga 校验全部通过；已移除重复消耗额度的旧 WASM WebView2 工作流并开放 `workflow_dispatch`。截图因果、帧率与实际加速尚未实机验证。  
> **托管构建阻碍**：远端仓库触发 Actions 返回 HTTP 422：`Actions has been disabled for this repository`（仓库 Actions 权限接口仍显示 `enabled=true`，通常为账号 Actions 额度/计费限制或仓库开关挂起）。待在 GitHub 恢复 Actions 后可直接手动触发 `build-ruffle-native.yml` 产出新运行时并封装交付。  
> **最近已交付**：`f2c86bd1f20ddb49da18a73391ab980efc883fda`（[Actions 47564808381](https://github.com/lllcc666/ruffle/actions/runs/47564808381)，24 份补丁）；运行时 `e2cb1f60...`，宿主 `f7a1ae0c...`。24 份补丁累积应用、核心编译、5 项内嵌资源及交付后 12 项原版输入校验通过，实机收益尚未量化。  
> **上一交付**：`3b942238f6d0e4d613488769ee3bb69876bee431`（[Actions 47562410820](https://github.com/lllcc666/ruffle/actions/runs/47562410820)，23 份补丁）；本地 11 项缓冲池测试、资源与原版输入校验通过。  
> **上一交付对照**：`bcdf47a5` 用户反馈有所优化、CPU 和内存占用仍偏高，暂无同场景量化对照。  
> **上一对照版**：`6f5eb53c537799b57f945d80a97880e6e8267906`（[Actions 47552797217](https://github.com/lllcc666/ruffle/actions/runs/47552797217)，18 份补丁），运行时 `4510722d...`，宿主 `68fb63d7...`。  
> **第四版对照**：`aa5b56dacfa819a7ebbe5394fdb7436fbc5b5500`（[Actions 47541923946](https://github.com/lllcc666/ruffle/actions/runs/47541923946)）。  
> **历史流水账**：2026-12-05 至 12-06 早期逐轮日志、AS3 原始分析与版本判定记录见 [历史兼容流水账](archive/runtime-compatibility-history-2026-12-05.md)。

---

## 1. 兼容问题总览与证明状态

| 问题域 | 根因摘要（AS3 ↔ Ruffle） | 当前最高证明级别 | 关联补丁 |
|---|---|---|---|
| **更新日志乱码** | `NewspaperModule` / `NewDLL` 调用 `readMultiByte("cn-gb")`；原版 Ruffle 将未知编码回退为 UTF-8。 | **托管编译通过**（待实机重点复核） | `#04` |
| **文字空白 / 清晰度** | 1) 请求未安装字体（`HarmonyOS Sans SC Regular`）无回退；2) 默认 `Times New Roman` 精确命中后无汉字字形直接丢字；3) 设备字体粗细/斜体未透传；4) 宋体小字缺少原生点阵对齐。 | **`4768af70` 实机已验证出字**（小字偏模糊待继续评估） | `#02`, `#03` |
| **进图卡死 / GPU 设备移除** | 大尺寸地图缓存和离屏目标会增加 GPU 分配压力；离屏池的旧预算只按尺寸键计数，不能限制同键的多张空闲纹理。 | **`c3f243a5` 实机记录了长离屏绘制与 DX12 设备移除；原因尚未确定** | `#06` |
| **战斗掉帧** | 旧版 `4768af70` 在记录的战斗段约 11.3 次渲染提交/秒；日志只报告超过 80 ms 的慢帧，不能据此将余下耗时归因于 AVM2。第四版也出现过高耗时的离屏绘制和提交段。 | **尚需按阶段测量 CPU 墙钟耗时与帧分布，并结合实机结果定位热点** | `#04`, `#05`, `#06` |
| **资源加载 / 宿主集成** | `URLLoader.close()` 空实现与进度时机；`Loader` 停止时显示子树清理；嵌入式子窗口句柄、焦点、禁快捷键/拖放与 panic/追加日志。 | **托管编译通过 / 离线资源校验通过** | `#01`, `#02`, `#04` |

---

## 2. 补丁顺序与子系统划分矩阵（原 28 份补丁无损收敛）

配方定义于 [tools/build-ruffle-native.ps1](../tools/build-ruffle-native.ps1)，每次构建在固定 `v0.8.0` 上按 `#01 → #06` **顺序累积应用**。其中 `#01` 保持原字节不变以兼容既有 `native-build-provenance.txt` 的 CMake 校验；`#02` 叠加在 `#01` 的 `desktop/` 之上；`#02–#06` 五份子系统补丁按目录域**完全正交、零跨补丁冲突**，且与原 `#01–#28` 叠加后的源码树（`4b6654ccc656a0b632d663ebd28f0a84502d237d`）逐字节一致：

| # | 补丁文件 | 独占 / 触及的上游路径域 | 合并涵盖的原补丁与核心改动 |
|---|---|---|---|
| 01 | [ruffle-native-host-child.patch](ruffle-native-host-child.patch) | `desktop/Cargo.toml`, `app.rs`, **`backends/ui.rs`**, `gui.rs`, `gui/controller.rs`, **`main.rs`** | 原 `#10`：嵌入模式子窗口、焦点、禁快捷键/拖放、`MOLEHERO_PANIC_LOG` |
| 02 | [ruffle-desktop-shell-and-fonts.patch](ruffle-desktop-shell-and-fonts.patch) | **`desktop/src/backends/ui.rs`**, **`desktop/src/main.rs`** | 原 `#14`, `#16`, `#17`, `#21(desktop)`：设备字体 CJK 回退、粗斜体透传、`ruffle.log` 追加写入、panic PID 与 UTC 时间记录 |
| 03 | [ruffle-text-and-fonts.patch](ruffle-text-and-fonts.patch) | `core/src/html/layout.rs`, `core/src/font.rs`, `core/src/font/*`, `core/src/display_object/edit_text.rs` | 原 `#03`, `#08`, `#15(layout)`：HTML 布局全路径设备字体 CJK 回退与字体探针、Windows 12–17 ppem 宋体原生点阵绘制 |
| 04 | [ruffle-avm2-and-loader.patch](ruffle-avm2-and-loader.patch) | `core/src/avm2/**`, `core/src/display_object/movie_clip.rs`, `core/src/loader.rs`, `frontend-utils/src/backends/navigator.rs` | 原 `#01`, `#04`, `#06`, `#07`, `#09`, `#22`, `#24`, `#26`：`cn-gb` 编码、`Dictionary` 弱键、`Loader` 停止边界、`MovieClip` 标签缓存与免场景名分配、`URLLoader` 取消/分块进度、事件派发栈内快照与只读免写屏障 |
| 05 | [ruffle-frame-and-diagnostics.patch](ruffle-frame-and-diagnostics.patch) | `core/src/player.rs`, `core/src/frame_lifecycle.rs`, `core/src/frame_diagnostics.rs` | 原 `#05`, `#18`：`run_frame` 浮点毫秒补帧预算、按 Player 独立统计帧/AVM2/update/render CPU 墙钟分位数 |
| 06 | [ruffle-wgpu-and-bitmap.patch](ruffle-wgpu-and-bitmap.patch) | `core/src/bitmap/bitmap_data.rs`, `render/wgpu/**` | 原 `#02`, `#11–#13`, `#15(wgpu)`, `#19–#21(wgpu)`, `#23`, `#25`, `#27`, `#28`：按块空位图跳过上传、离屏单采样直绘与 0 MSAA 预算、192 MiB 纹理池与 64 MiB 读回池、透明位图按行读回、透明 `HardLight` 防除零、慢离屏与慢读回分段计时探针 |

---

## 3. 实机日志快速排查剧本

当用户提供实机反馈或日志（目录：`%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\`）时，按顺序核对：

1. **先读 `host.log`（UTF-16LE）确认版本**：核对末条 `[YYYY-MM-DD HH:MM:SS] runtime-sha256=... host=...` 是否匹配预期交付版本（最近交付的运行时为 `e2cb1f60…`，6f 版为 `4510722d…`，第四版为 `c3f243a5…`），避免拿旧版 EXE 日志误判。
2. **再读 `runtime-panic.log` 查致命崩溃**：确认是否仍出现 `wgpu error: Out of Memory`（`wgpu_core.rs:1637:26`）或 `0x887A0005` 设备移除。
3. **最后在 `ruffle.log` 检索诊断探针**：
   - `Bitmap textures after` — 每 600 帧输出累计新建纹理数量和估算字节；不是当前显存占用。第四版还报告回收命中。
   - `Slow offscreen draw` — 离屏绘制命令数和 CPU 墙钟耗时；
   - `Slow frame:` — 统计 `bitmap caches + draw + submit` 的 CPU 墙钟耗时；第四版额外统计绘制命令类型。
   - `Font resolution:` — 检查字体回退命中。
   - `frame diagnostics` — 各阶段独立窗口的 CPU 墙钟均值、p95 和最大值；update 包含所有 update 调用，各阶段可能重叠。

---

### 离线验证与合成基准

- 工作区的 28 份补丁已按顺序累积应用，并通过 Rust 1.100.1 离线 `cargo check -p ruffle_core -p ruffle_render_wgpu`；HardLight 着色器经 Naga 30.0.2 解析及验证。独立夹具在 GTX 1650 Ti / DX12 上验证了透明、半透明和不透明目标，以及透明源保留目标；尚未进行原版 Flash 对照或游戏实机验证，新增标签优化的整帧收益未知。
- 已交付配方的 24 份补丁已按顺序累积应用；基于当前 28 份补丁的源码，事件分发器 9 项和影片剪辑事件分发 5 项上游离线回归通过，覆盖监听器查询、优先级、取消、目标及分发期间添加监听器。此前交付的新增补丁通过本地 `ruffle_core`、`ruffle_render_wgpu` 编译和 11 项缓冲池单元测试。此前纹理池在默认和调试标签配置下各通过 9 项隔离测试，帧诊断 4 项、位图行复制 4 项、缓冲映射与 panic 诊断 4 项测试通过。
- [事件监听器重入夹具](../tools/audit/ruffle-event-dispatch-mutation/README.md) 在只读分发优化前和全部 28 份补丁后分别用独立构建目录运行，结果均符合相同预期；覆盖不同优先级、重复注册、分发时增删监听器、嵌套分发、查询和立即停止传播。此结果是 Ruffle 版本间的离线回归，尚未与 Flash Player 对照。
- Windows GNU / Rust 1.100.1 的合成基准中，透明位图读回的按行复制：65×256、200 次为 4.245→0.412 ms；1024×512、20 次为 15.316→4.271 ms。空位图 4 MiB 判零约 1.109–1.170→0.243–0.251 ms。正式构建使用 Rust 1.99 / MSVC；这些局部结果不代表整游戏帧率或实机收益。
- 位图区域读取借用候选：使用同底层 `RefCell` 的独立合成夹具，六轮各 500 万次读取的中位耗时为原实现 21.210 ms、候选 21.429 ms；清洁、CPU 脏区、GPU 脏区相交/不相交及空区域的模型检查通过。夹具不是完整 Ruffle 调用链，未测得稳定收益，因而没有修改运行时。
- 标签优化后的上游回归：四项 `movieclip_currentlabels`（含重复标签）、一项 `movieclip_currentscene` 和一项 `movieclip_scenes` 均通过。
- [独立标签身份夹具](../tools/audit/ruffle-currentlabels-identity/README.md) 构造两个场景、四个标签；优化前与 28 份补丁后的源码分别以独立构建目录运行，输出均符合同一预期。验证范围包括数组与标签对象身份、快照修改隔离、场景对象身份、只读标签赋值的 `ReferenceError #1074` 和原型读取；这些不是 Flash Player 实测。
- 像素反预乘候选的局部合成对照覆盖 65,536 种 alpha/通道组合，输出一致；六轮每轮约 210 万像素的中位耗时，全透明 5.530→4.707 ms、全不透明 7.075→5.338 ms、混合 6.054→6.569 ms、半透明 5.138→6.002 ms。混合输入未见稳定收益且缺少游戏像素分布，未加入运行时。
- 用户对 21 补丁版反馈有所优化；当前 24 补丁桌面包由工作区宿主源码构建，托管编译、运行时来源、五项内嵌资源及交付后 12 项原版输入基线均已核对。尚无同场景的帧率、内存或长期稳定性量化对照。

### 2026-12-06 区域地图与长帧线索

区域地图资源 `MapAllModule.swf` 的 `RES_map1/RES_map2 → Sprite153 → Shape152` 含 938 条低透明度白色线段，其上有半透明 HardLight 位图图层。HardLight 在源像素不透明而目标完全透明时原先计算 `dst.rgb / dst.a`；#25 避免此处除以零，但尚无证据证明它导致截图中的线条。图层内容和原版呈现需实机对照，不应删除原始线条。

最新 `e2cb1f60…` 会话曾记录 459 条命令约 394 ms、647 条命令约 616 ms 的离屏绘制，以及 189 ms 的渲染慢帧。现有日志未标记游戏场景，时间均为 CPU 墙钟，不能推断 GPU 执行时间或直接归因切图、战斗。#27 对超过 40 ms 的离屏绘制记录目标尺寸、直接路径、回退原因、准备、命令编码与 flush 时间；#28 对慢读回分别记录提交、映射等待与数据处理时间。这些均为 CPU 墙钟，需在相同场景复测后进一步定位。

## 4. 继续排查的方向

1. **第四版实机线索**：`c3f243a5` 在 2026-12-06 01:41 的运行记录中出现 1.38 秒的离屏绘制墙钟耗时，随后出现 DX12 设备移除 `0x887A0005`；不能仅凭日志断定 OOM、TDR 或驱动哪项是根因。
2. **纹理生命周期与预算**：离屏池需按实际空闲纹理数量计费；位图回收须先证明底层句柄与排队命令的生命周期和顺序安全，不应直接将 `create_empty_texture` 接入现有回收器。统计的累计创建字节不是当前或峰值显存。
3. **战斗性能与画质**：分别测量帧推进、显示列表遍历、渲染提交和时间分布；当前离屏与 CAB 的单采样策略可能降低部分内容的抗锯齿质量，需要结合显存和画面对比验证。CPU 墙钟不等于 GPU 执行时间。
4. **地图像素读回**：地图寻路位图绘制后会通过 `getPixel32` 读取；通常每张 GPU 脏位图在首次相交读取时同步一次，随后从 CPU 读取。上一交付版本的读回缓冲池未设置明确的空闲内存上限；当前 #23 将空闲逻辑字节限制为 64 MiB，可能增加重复分配，不限制在用或 GPU 在途资源。不能把潜在保留直接当作崩溃原因。
5. **混合层活跃纹理**：第四版日志曾在一些帧记录约 49 个顶层 blend；上游混合路径可能创建与目标同尺寸的中间纹理并同时保留。192 MiB 预算只约束空闲缓存，不能约束活跃或 GPU 在途资源；需要按帧测量真实纹理数量、尺寸和峰值，并验证任何裁剪或释放策略的遮罩、滤镜和混合结果。
6. **帧广播空派发**：战斗动画的 `play()` / `stop()` 会增删 `ENTER_FRAME` 监听器，而现有广播列表保留仍存活对象的弱引用。直接删除条目可能改变重入时的顺序；广播共享事件对象，其阶段可能被嵌套派发修改，不能简单跳过阶段恢复。推迟事件写借用可减少空派发的 GC 写屏障，但会给有监听器的路径增加只读借用；缺少空派发占比和同场景耗时，无法判断总体收益，暂不修改。

## 5. 实机对照方法

- 保持同一台机器、相同画面设置、窗口大小、图形后端和相近网络条件；记录运行时 SHA 和驱动版本。
- 在相同路线重复切换地图至少 10 次，记录每次切换耗时、卡顿、专用 GPU 内存峰值及是否崩溃；重启程序后再进行另一版本的对照。
- 在相近战斗场景分别观察至少 3 场，记录帧时间或帧率分布、最低值和卡顿位置；结合运行日志的阶段统计比较中位数及高分位耗时。
- 核对文字和边缘画质；由用户自行操作，分享日志前先删除账号、网络地址等敏感内容。
- 对比相同指标后再计算提升倍数；补丁通过检查、编译成功或累计纹理创建量都不能代替实机帧率和稳定性结果。
