# WebView2 导航离线夹具

`webview2_navigation_fixture.cpp` 是独立的 Windows/WebView2 检查程序。它复用正式宿主的 `ShellNavigationGuard`，读取仓库内真实的 `launcher/client/ui/index.html`，验证：

- `NavigateToString` 的首个导航被接受，首屏完成且消息来源为 `about:blank`。
- 页面发出的 viewport 数值通过与宿主相同的解析、范围和窗口矩形裁剪规则。
- 首屏完成后的第二次 `data:` 导航被拒绝，其完成事件不被当成首屏失败；之后页面仍能返回有效的 viewport 消息。
- 两种不同宽高的页面中，实际 viewport 均保持原版舞台 990∶560。标题栏和按钮分别使用拖动与非拖动区域，最大化状态消息更新还原按钮，三个窗口按钮会发出对应命令。

夹具**不运行正式桌面程序、Ruffle、游戏或 SWF，不连接游戏服务器，也不注入系统键鼠**。它在屏幕外创建不激活的 WebView2 窗口。viewport 规则在夹具内复写，测试没有调用正式宿主的私有解析方法；按钮由页面脚本触发，并未执行操作系统窗口操作。测试通过不代表最终宿主、真实鼠标拖动、游戏输入、网络功能或实机游玩已经验证。

## 构建和运行

在仓库根目录打开 PowerShell，使用已安装的 Visual Studio 2022 Build Tools 和 Windows SDK。以下示例使用本项目本地依赖目录中的 WebView2 SDK `1.0.3595.46`，并要求本机已安装支持 `ICoreWebView2Environment7` 的 WebView2 Runtime，以便核验配置目录；如 SDK 位于其他位置，调整 `$fixtureSdk`。示例在系统临时目录下创建随机命名的新目录，不能指向正式客户端、旧浏览器配置或旧测试输出。

```powershell
& 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\Launch-VsDevShell.ps1' -Arch amd64 -HostArch amd64 -SkipAutomaticLocation

$fixtureSdk = Join-Path (Get-Location) 'tools\dependencies\webview2-1.0.3595.46\build\native'
$fixtureBase = Join-Path $env:TEMP ('molehero-webview2-fixture-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $fixtureBase -ErrorAction Stop | Out-Null
$fixtureExe = Join-Path $fixtureBase 'fixture.exe'
$fixtureObj = Join-Path $fixtureBase 'fixture.obj'
$fixtureOutput = Join-Path $fixtureBase 'run'

cl.exe /nologo /MT /std:c++20 /EHsc /W4 /utf-8 /DUNICODE /D_UNICODE `
  "/I$(Join-Path $fixtureSdk 'include')" "/Fe$fixtureExe" "/Fo$fixtureObj" `
  'launcher\client\tests\webview2_navigation_fixture.cpp' /link /SUBSYSTEM:WINDOWS `
  (Join-Path $fixtureSdk 'x64\WebView2LoaderStatic.lib') `
  version.lib advapi32.lib ole32.lib shell32.lib shlwapi.lib uuid.lib user32.lib ntdll.lib
if ($LASTEXITCODE -ne 0) { throw 'Fixture compilation failed.' }

$fixture = Start-Process -FilePath $fixtureExe -ArgumentList ('"' + $fixtureOutput + '"') `
  -WorkingDirectory (Get-Location).Path -WindowStyle Hidden -PassThru -Wait
"fixture exit code: $($fixture.ExitCode)"
"fixture output: $fixtureOutput"
Get-Content -LiteralPath (Join-Path $fixtureOutput 'fixture.log') -Encoding Unicode
```

运行参数必须是尚不存在的输出目录；夹具自行创建它，如果该目录已存在就直接退出，不复用里面的任何文件。`run/profile` 是本次专用 WebView2 用户数据目录，`run/fixture.log` 是 UTF-16LE 日志；夹具还通过进程级环境变量指定并核验 profile，避免复用正常浏览器或客户端数据。日志记录导航类型、状态和 viewport 数值，不记录 HTML 正文或账户资料。测试结束后输出保留供核查，不会自动清理。

退出码 `0` 且日志出现 `PASS` 表示上述夹具检查通过；`2` 表示准备、构建环境或 WebView2 API 调用失败，`3` 表示预期的导航行为未通过，`4` 表示等待事件超时。夹具必须从仓库根目录运行，以便读取真实 HTML。日志和专用 profile 只用于离线复核，实际效果仍需用户自己启动正式客户端验证；核验结束后请及时清理临时输出目录（`Remove-Item -LiteralPath $fixtureBase -Recurse -Force`）。
