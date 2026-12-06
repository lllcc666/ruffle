# 桌面宿主离线测试

在仓库根目录运行（需要 PowerShell 7、MSVC 2022 Build Tools 和 Windows SDK）：

```powershell
pwsh -NoProfile -File launcher/client/tests/run-shell-paths-test.ps1
pwsh -NoProfile -File launcher/client/tests/run-webview2-fixture.ps1
```

两个脚本分别使用固定的 `build/fixture-shell-paths` 和 `build/fixture-webview2`，拒绝覆盖已存在目录，结束时清理测试产物。WebView2 夹具还需要本地 WebView2 SDK `tools/dependencies/webview2-1.0.3595.46` 和支持 `ICoreWebView2Environment7` 的 WebView2 Runtime。

`shell_paths_test.cpp` 直接调用宿主共用的目录检查，覆盖游戏与状态/存档的相同、父子、大小写和相似路径，尚不存在的 profile，以及目录联接指向游戏目录时的拒绝行为。它检查被拒绝时不创建 profile 或修改进程环境变量。

`webview2_navigation_fixture.cpp` 在屏幕外运行隔离的 WebView2，读取真实 UI，复用宿主的导航守卫、profile 路径比较和 viewport 解析。它验证继承的错误 profile 环境变量被覆盖、实际 profile 与预期一致、首屏导航和消息来源、二次导航拒绝、不同窗口尺寸的 viewport、标题栏和按钮消息；还覆盖无效窗口矩形、越界坐标、DPR 边界和非法消息。

夹具不启动正式客户端、Ruffle、游戏或 SWF，不连接游戏服务器，也不注入系统键鼠。通过不代表游戏输入、联网、实机性能或最终宿主的完整行为已经验证。
