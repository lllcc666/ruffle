# 摩尔勇士 WebView2 桌面客户端

本目录包含现行 **C++20 WebView2 单 EXE 桌面宿主** 源码，将原生 Ruffle 运行时、UI（[ui/index.html](ui/index.html)）与开源许可证全部嵌入单个 EXE。需要系统已安装 Microsoft Edge WebView2 Runtime。

> 当前最新交付与完整协议说明见 [docs/desktop-webview2-client.md](../../docs/desktop-webview2-client.md)，构建与依赖工具链见 [docs/development.md](../../docs/development.md)。

## 目录文件

- [molehero_client.cpp](molehero_client.cpp)：WebView2 窗口宿主、无边框标题栏拖动/缩放、运行时释放与子进程生命周期管理、`host.log` 会话横幅写入。
- [shell_navigation.h](shell_navigation.h)：`ShellNavigationGuard`，控制一次性 `NavigateToString` 首屏导航与消息 origin 白名单。
- [shell_paths.h](shell_paths.h)：启动前目录隔离、WebView2 profile 配置和实际路径核验。
- [shell_viewport.h](shell_viewport.h)：宿主和离线夹具共用的 viewport 数值解析和裁剪。
- [ui/index.html](ui/index.html)：可扩展现代桌面界面，与宿主通过 WebMessage 通信（`viewport`、`command` ↔ `status`、`windowState`、`requestViewport`）。
- [CMakeLists.txt](CMakeLists.txt)：配置期核对运行时 SHA-256、`native-build-provenance.txt` 与 `docs/ruffle-native-host-child.patch` 三方一致，并打包 RCDATA 资源 `1001–1005`。
- [RUFFLE-LICENSE.md](RUFFLE-LICENSE.md)：内嵌为 RCDATA `1002` 的 Ruffle 开源许可证文本。
- [tests/README.md](tests/README.md)：离线 WebView2 导航夹具（验证导航许可与真实页面消息，不启动游戏或 Ruffle）。

## 快速构建（MSVC 2022 + CMake）

```powershell
cmake -S launcher/client -B build/desktop-f2c86bd1-01 -G "Visual Studio 17 2022" -A x64 `
  -DMOLEHERO_RUFFLE_EXE="$PWD/runtime/native/<commit>/ruffle-molehero-native-v0.8.0-win64.exe" `
  -DMOLEHERO_RUFFLE_SHA="<verified-executable-sha256>" `
  -DMOLEHERO_WEBVIEW2_SDK="$PWD/tools/dependencies/webview2-1.0.3595.46"
cmake --build build/desktop-f2c86bd1-01 --config Release --parallel
```
