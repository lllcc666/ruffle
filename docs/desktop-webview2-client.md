# WebView2 桌面宿主

`launcher/client/` 是 Windows C++20 WebView2 外壳，负责子窗口、输入、导航限制与日志；Ruffle 运行时源码位于仓库根目录。构建、交付与参数统一见 [开发指南](development.md)，轮次与产物见 [轮次台账](ROUNDS.md)。

## 结构

| 路径 | 作用 |
|---|---|
| `launcher/client/CMakeLists.txt` | 配置期校验运行时 SHA、WebView2 SDK 与资源输入 |
| `launcher/client/molehero_client.cpp` | 主进程：WebView2 环境、窗口、输入、子进程启动与日志 |
| `launcher/client/shell_navigation.h` | 导航守卫策略 |
| `launcher/client/shell_paths.h` | profile/游戏目录隔离检查、`--graphics auto` 解析 |
| `launcher/client/shell_viewport.h` | 视口与 DPR 换算 |
| `launcher/client/shell_multiclients.h` | 本机 MultiClients TCP 协议服务端（规范条序 117、101 置空昵称回传） |
| `launcher/client/shell_avatar.h` | 右侧条带头像处理（自标定/洪泛/去色溢/x_rel=96 防线） |
| `launcher/client/shell_users_store.h` | 原版 `Users.json` 无损存储（126-129）+ 旧登录存档一次性清理 |
| `launcher/client/shell_audio.h` | WASAPI 按子进程 PID 静音（仅活动窗口发声） |
| `launcher/client/ui/index.html` | 内嵌 Fluent UI 启动页（990×560 视口） |
| `launcher/client/tests/` | 三套离线夹具：路径守卫、导航夹具、多开协议测试（124 项） |

## PE 内嵌资源

RCDATA 1001–1005 依次为原生运行时、Ruffle 许可证、UI HTML、WebView2 LICENSE 与 NOTICE；交付流程默认经 `mh.ps1 verify`（`Test-MhEmbeddedResources`）比对五项 SHA-256。CMake 配置期在 `client_embedded.rc` 首行记录五项 SHA，`Test-MhCmakeReuse` 据此感知嵌入资源漂移自动重配，日常改 UI 无需手动 `-Clean`。

## 消息协议

- 前端 → 宿主：`command`（`setSidebar`/`addWorkspace`/`closeWorkspace`/`setOption`/`refreshAvatar`/窗口控制等）、`viewport x y width height dpr`。
- 宿主 → 前端：`state`（全量工作区快照：会话/选项/连接态）、`status`、`windowState`、`requestViewport`、`sidebarAnim`（侧栏滑移进度）、`toast`（轻提示）。

## 导航守卫

区分首屏 `data:text/html` 与 `about:blank` 的消息源，仅允许首个首屏导航，拒绝外跳或后续 `data:` 导航。

## 路径与日志

| 用途 | 路径 |
|---|---|
| 宿主配置 | `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\config\` |
| 日志 | `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\`（`host.log`、`ruffle.log`、`runtime-panic.log`） |
| 运行时与许可证 | `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\runtime\`、`…\licenses\` |
| WebView2 profile | `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\webview2\` |
| 存档 | 沿用原生 Ruffle 默认目录。**禁止代理查看或修改存档。** |

`host.log` 为 UTF-16LE、本地时间，启动行带 `runtime-sha256`；`ruffle.log` 为 UTC。诊断入口统一走 `mh.ps1 report` / `mh.ps1 logs`，不要手写临时 UTF-16LE 解析。

## 子进程环境

宿主构造子进程环境块时**丢弃**父进程的 `MOLEHERO_PARENT_HWND`、`MOLEHERO_PANIC_LOG` 与 `RUST_LOG`，再写入自己的值：

| 变量 | 宿主写入值 |
|---|---|
| `MOLEHERO_PARENT_HWND` | 父窗口句柄（十进制） |
| `MOLEHERO_PANIC_LOG` | 上述 `runtime-panic.log` 绝对路径 |
| `RUST_LOG` | `warn,ruffle=info,avm_trace=off` |

其余运行时变量（`MOLEHERO_HEAP_STATS`、`MOLEHERO_WGPU_BLOCK_MIB`、`MOLEHERO_AVM2_PROFILE`、`MOLEHERO_GC_BUDGET_MS` 等）原样透传，完整清单与默认值见 [开发指南的环境变量参考](development.md#环境变量参考)。子进程参数还包含原生窗口、DX12、存储、网络与文件系统限制。

## 构建期参数

| 变量 | 说明 |
|---|---|
| `MOLEHERO_RUFFLE_EXE` | 待内嵌运行时 EXE 路径 |
| `MOLEHERO_RUFFLE_SHA` | 期望 SHA-256，配置期不一致即失败 |
| `MOLEHERO_WEBVIEW2_SDK` | WebView2 SDK 目录（`tools/dependencies/`） |

## Ruffle 子进程与账号存储

- 启动参数：`--no-gui --graphics auto --frame-rate 30 --align top_left --force-align --letterbox off`；分槽缓存/存档按会话实例隔离（`shell_paths.h`）。
- 账号：命令 126-129 直连原版 `%APPDATA%\RecMoleHero\Users.json`（`shell_users_store.h` 无损读写，空路径安全禁用）；首次启动一次性清理 Ruffle 旧登录存档（`launcher.ini: clearedRuffleAccounts`）。
- 声音：WASAPI 按子进程 PID 静音（`shell_audio.h`），仅当前活动窗口发声，后台窗口自动静音，可在设置面板关闭。
- 头像：进图后经 `WM_APP+0x432` 按需捕获右侧条带，`shell_avatar.h` 纯通用算法生成透明 PNG（规范条序 117 保证 bar 下标一致）。

## 边界

- profile 与游戏目录进行隔离检查；目录状态可能在检查后变化，隔离检查不是文件系统事务。
- 离线夹具**不**代表真实游戏输入、联机、画质或系统级策略行为。
