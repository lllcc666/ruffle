# 摩尔勇士 WebView2 桌面客户端

本目录包含现行 **C++20 WebView2 单 EXE 桌面宿主** 源码，将原生 Ruffle 运行时、UI（[ui/index.html](ui/index.html)）与开源许可证全部嵌入单个 EXE。需要系统已安装 Microsoft Edge WebView2 Runtime。

> 当前最新交付与完整协议说明见 [docs/desktop-webview2-client.md](../../docs/desktop-webview2-client.md)，构建与依赖工具链见 [docs/development.md](../../docs/development.md)。

## 目录文件

- [molehero_client.cpp](molehero_client.cpp)：WebView2 窗口宿主、无边框标题栏拖动/缩放、运行时释放与子进程生命周期管理、`host.log` 会话横幅写入。
- [shell_navigation.h](shell_navigation.h)：`ShellNavigationGuard`，控制一次性 `NavigateToString` 首屏导航与消息 origin 白名单。
- [shell_paths.h](shell_paths.h)：启动前目录隔离、WebView2 profile 配置和实际路径核验。
- [shell_viewport.h](shell_viewport.h)：宿主和离线夹具共用的 viewport 数值解析和裁剪。
- [shell_multiclients.h](shell_multiclients.h)：本机 MultiClients TCP 协议服务端（规范条序 117、101 置空昵称回传、面板移屏）。
- [shell_avatar.h](shell_avatar.h)：右侧条带头像处理纯函数（几何自标定、逐行底色洪泛、线性去色溢、x_rel=96 三层防线）。
- [shell_users_store.h](shell_users_store.h)：原版 `Users.json` 无损存储（126-129，空路径安全禁用）+ 一次性旧登录存档清理。
- [shell_audio.h](shell_audio.h)：WASAPI 按子进程 PID 静音（仅活动窗口发声）。
- [ui/index.html](ui/index.html)：Win11 Fluent UI，与宿主通过 WebMessage 通信（`command`/`viewport` ↔ `state`/`status`/`windowState`/`requestViewport`/`sidebarAnim`/`toast`）。
- [CMakeLists.txt](CMakeLists.txt)：配置期核对运行时 SHA-256 与直接源码来源记录（兼容旧版来源文件），并打包 RCDATA 资源 `1001–1005`；构建目录固定 `build/desktop-de2bf33f`。
- [RUFFLE-LICENSE.md](RUFFLE-LICENSE.md)：内嵌为 RCDATA `1002` 的 Ruffle 开源许可证文本。
- [tests/](tests/README.md)：三套离线夹具（路径守卫、导航夹具、多开协议 124 项），不启动游戏或 Ruffle。

## 构建与交付（统一入口）

细节见 [桌面端文档](../../docs/desktop-webview2-client.md) 与 [桌面端迭代 SOP](../../docs/workflows/desktop-iteration.md)：

```powershell
pwsh -NoProfile -File tools/mh.ps1 test -HostTests   # 三套测试并行
pwsh -NoProfile -File tools/mh.ps1 deliver -RunTests  # 复用运行时增量交付
```
