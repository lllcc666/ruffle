# 摩尔勇士自定义窗口

这是独立的 Win32 C++ 外壳。窗口、按钮、布局和本地 SWF 选择均由 `native_launcher.cpp` 控制，适合继续添加宿主功能。原生运行时作为资源嵌入；启动时校验并释放到当前用户的本地应用数据目录，由它在画面区创建子窗口。构建结果不包含游戏。

宿主需要使用带 `docs/ruffle-native-host-child.patch` 的原生 Actions 工件，普通桌面版不支持嵌入协议。CMake 会检查 EXE SHA-256、工件的来源清单以及该补丁的摘要；来源清单本身不是数字签名，应先从指定仓库的成功 Actions 运行获取工件，并与官方工件摘要核对。安装脚本参见 `tools/install-actions-build.ps1`。

在已安装 MSVC 2022、Windows SDK 和 CMake 的 Windows x64 环境中，以所选工件的实际路径与摘要替换以下占位内容：

```powershell
cmake -S launcher/native -B build/native -G "Visual Studio 17 2022" -A x64 `
  -DMOLEHERO_RUFFLE_EXE="D:/path/to/verified/ruffle-molehero-native-v0.8.0-win64.exe" `
  -DMOLEHERO_RUFFLE_SHA="<artifact-executable-sha256>"
cmake --build build/native --config Release --parallel
```

`build/native/Release/MoleHero.exe` 是单文件入口；内嵌许可证可从界面打开。原生运行时依赖 Windows 和 Visual C++ x64 运行库。运行时配置、缓存、存档和最后选择的路径位于 `%LOCALAPPDATA%\MoleHeroRuffle\CustomUI`，不写入原游戏目录。宿主允许所选 SWF 使用 TCP，应只打开信任的本地内容；默认关闭可能包含登录数据的 ActionScript trace。源码与编译成功不代表用户环境、游戏登录或战斗已验收。
