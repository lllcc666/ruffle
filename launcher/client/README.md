# 摩尔勇士 WebView2 桌面客户端

该客户端使用 WebView2 承载可扩展的本地 HTML/CSS 界面；游戏视口嵌入经过托管编译的原生运行时，以支持本地 SWF、原生 TCP 和既有运行时补丁。界面资源、运行时和许可证均打入单个 EXE；系统需要安装 Microsoft Edge WebView2 Runtime。

将生成的 EXE 放在完整客户端目录中，双击后自动打开同目录的 `Client.swf`。不会复制、修改或打包原游戏；游戏运行时的数据继续使用原生 Ruffle 默认的 `%LOCALAPPDATA%\ruffle\SharedObjects`，以便沿用之前直接运行 Ruffle 的账号记忆。客户端自身的配置、缓存和日志位于 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop`。

`ui/index.html` 控制界面，`molehero_client.cpp` 管理 WebView2、游戏子窗口和进程。前端向宿主发送 `viewport x y width height dpr` 以及 `command restart|logs|licenses` 字符串；宿主向页面发送 `status` 和 `requestViewport` JSON 消息。游戏数据面板是后续扩展入口，目前没有接入角色或战斗数据。

构建使用 MSVC 2022、Windows SDK、CMake、Microsoft.Web.WebView2 1.0.3595.46 SDK，以及经过官方 Actions 核验、含当前宿主补丁的原生运行时和来源清单。SDK 的官方下载包 SHA-512 为 `cce1e82cc057469ada77c116b9192957e83553c32fb794874dc7723148a81408b1d9d544e6eb4b61c2fe1ce99b6b8a705068f8f0e037eb39b556f7a093674fad`。

```powershell
cmake -S launcher/client -B build/desktop -G "Visual Studio 17 2022" -A x64 `
  -DMOLEHERO_RUFFLE_EXE="D:/path/to/verified/ruffle-molehero-native-v0.8.0-win64.exe" `
  -DMOLEHERO_RUFFLE_SHA="<verified-executable-sha256>" `
  -DMOLEHERO_WEBVIEW2_SDK="D:/path/to/unpacked/WebView2-SDK"
cmake --build build/desktop --config Release --parallel
```

CMake 核对运行时摘要、来源清单和本地宿主补丁摘要；清单不是数字签名，获取工件时仍需核对 GitHub 官方运行记录和工件摘要。编译通过不代表游戏登录、输入法、服务器连接或战斗已经实机验证。
