# 摩尔勇士 WebView2 桌面客户端

## 1. 当前交付版（战斗贴图/缓存分段与任务对话字体修复）

| 项目 | 当前值 |
|---|---|
| 客户端安装路径 | `D:\new-molehero\Client\摩尔勇士桌面版-战斗贴图字体修复-1a32276c.exe`（独立文件，原游戏文件未改写） |
| 工作区最新验证构建 | [MoleHeroDesktop.exe](../build/desktop-f2c86bd1-01/Release/MoleHeroDesktop.exe)（28,180,992 字节；复用固定构建目录） |
| 已交付宿主 EXE SHA-256 | `e4733425e5c418d2cab378e51253dc91fc9da2fe2d953303271e8706ae292a7c` |
| 内嵌原生运行时 | `04db78d0e044b5c0cb8a4bb9896da7303d85b10d2549969843ad7a7ba0d4bbb2`（配方 `1a32276c`，[Run 47665377031](https://github.com/lllcc666/ruffle/actions/runs/47665377031)） |
| 核心宿主源码 | [molehero_client.cpp](../launcher/client/molehero_client.cpp)、[shell_navigation.h](../launcher/client/shell_navigation.h)、[ui/index.html](../launcher/client/ui/index.html)、[CMakeLists.txt](../launcher/client/CMakeLists.txt)、[RUFFLE-LICENSE.md](../launcher/client/RUFFLE-LICENSE.md) |

> 新包包含离屏绘制与纹理缓存优化，已交付并完成离线构建及资源核验，尚未由用户实机验证；宿主隔离修复详情见 [工程审查记录](engineering-review.md)。

---

## 2. 运行机制、数据目录与接口速览

- **自动装载与存档复用**：置于原客户端目录后自动加载同目录 `Client.swf`；玩家存档沿用原生 Ruffle 默认路径 `%LOCALAPPDATA%\ruffle\SharedObjects`；桌面客户端自身释放的运行时、配置与日志位于 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\`。
- **PE 内嵌资源（`RCDATA`）**：`1001` 原生 Ruffle EXE、`1002` Ruffle 许可证、`1003` 桌面 UI HTML、`1004` WebView2 LICENSE、`1005` WebView2 NOTICE（通过 [verify-embedded-resources.ps1](../tools/verify-embedded-resources.ps1) 校验全量一致）。
- **WebView2 ↔ 宿主 IPC**：
  - 前端 → 宿主：`viewport x y width height dpr`；`command restart|logs|licenses|minimize|maximize|close`。
  - 宿主 → 前端：JSON 消息 `status`（含 `运行时 <sha8>`）、`windowState`、`requestViewport`。
  - 导航守卫：[shell_navigation.h](../launcher/client/shell_navigation.h) 区分 `NavigateToString` 的 `data:text/html` 导航事件与 `about:blank` 消息 origin，仅放行首个首屏导航 ID 并拒绝外跳或二次 `data:` 导航。
- **子进程启动参数与环境变量**：
  - 命令行：`--no-gui --graphics dx12 --storage disk --config ... --cache-directory ... --save-directory ... --tcp-connections allow --filesystem-access-mode deny Client.swf`（`--graphics dx12` 为对照 Vulkan OOM 表现的诊断参数，待实机反馈后决定是否固定）。
  - 环境变量：`MOLEHERO_PARENT_HWND`、`MOLEHERO_PANIC_LOG`（指向 `cache\log\runtime-panic.log`）、`RUST_LOG=warn,ruffle=info,avm_trace=off`。

---

## 3. 校验状态与版本演进

- **第四版已通过离线校验**：17 份补丁在 `v0.8.0` 上 `17/17` 干净应用；Actions 编译产物与 `native-build-provenance.txt` 一致；MSVC 2022 Release x64 编译通过；PE 内嵌资源 `1001–1005` 校验通过；12 项原版输入核验与 [输入基线](audit-data/desktop-client-input-baseline.tsv) 一致。
- **当前版已通过离线校验**：六份补丁的托管工件来源与本地哈希一致，宿主离线夹具、5 项内嵌资源和交付后 12 项原版输入核验均通过；实机效果尚未量化。此前核心、wgpu 与相关单元测试结果见 [运行时兼容跟踪](runtime-compatibility.md)。
- **尚无量化对照**：长时间稳定性、相同场景的帧率及 CPU/内存变化尚未量化；由用户实机操作，并按 [对照说明](../tools/audit/FRAME-DIAGNOSTICS.md) 记录后分析。

| 阶段 | 配方提交 | 核心变化 | 状态 |
|---|---|---|---|
| v1 / v2（WebView2 初期与首屏修复） | `0435ad78` | 嵌入式子窗口焦点、`data:text/html` 首屏导航许可 | 已取代 |
| v3（异常捕获与离屏降采样） | `57dde9ac` / `1ae15059` | `runtime-panic.log`、4M 多重采样预算阈值 | 已取代 |
| 第四版前序（位图回收与字体修复） | `1d51fe37` / `6fe740bf` | 位图回收池、设备字体粗斜体与 CJK 回退、CAB 禁 MSAA | `4768af70` 已实机验证出字并进战 |
| 第四版 | `aa5b56da` | 旧显存预算与 `host.log` 会话横幅 | 已交付，日志显示仍有设备移除 |
| 第一阶段交付 | `6f5eb53c` | 纹理池逐项计费、停用不安全复用、帧诊断 | 保留供对照 |
| 上一交付 | `bcdf47a5` | 读回复制、空图检测与 GPU 错误诊断 | 用户反馈有所优化，CPU 和内存占用仍偏高 |
| 上一交付 | `3b942238` | 事件派发快照和空闲读回池预算 | 本地测试、托管编译、资源和原版输入核验通过 |
| 上一交付 | `f2c86bd1` | 避免只读事件监听器时触发 GC 写屏障 | 本地核心与托管编译、补丁累积应用、资源和原版输入核验通过 |
| 上一交付 | `78b040a8` | HardLight 透明目标修复、标签与离屏/读回诊断，以及宿主目录隔离修复 | 用户反馈切图卡顿和战斗掉帧 |
| 上一交付 | `84ee9f4d` | 安全离屏直绘、纹理缓存复用与大层分段 | 实机切图离屏慢帧归零；战斗中 124 层位图缓存仍抖动，且有贴图异常与任务对话缺字 |
| 当前交付 | `1a32276c` | 复杂混合/滤镜透明目标防除零、大位图缓存批式分段复用、`_sans`/`_serif`/`_typewriter` 与嵌入字体 CJK 回退 | 托管编译、13 项 DX12 回归、宿主夹具与 5+12 项离线校验通过，待用户实机验证 |
