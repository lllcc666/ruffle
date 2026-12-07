# WebView2 桌面宿主

`launcher/client/` 是 Windows C++20 WebView2 外壳，负责子窗口、输入、导航限制和日志；运行时源码位于仓库根目录。构建与交付参数统一见 [开发指南](development.md)。

- RCDATA 1001–1005 依次为原生运行时、Ruffle 许可证、UI HTML、WebView2 LICENSE 和 NOTICE；[资源校验脚本](../tools/verify-embedded-resources.ps1) 比较五项 SHA-256。
- WebView2 前端发送 `viewport x y width height dpr` 与 `restart/logs/licenses/minimize/maximize/close` 命令；宿主发送 `status`、`windowState`、`requestViewport`。
- 导航守卫区分首屏 `data:text/html` 和 `about:blank` 消息源，仅允许首个首屏导航，拒绝外跳或后续 data 导航。
- 宿主配置、运行时和日志位于 `%LOCALAPPDATA%/MoleHeroRuffle/Desktop/`；存档沿用原生 Ruffle 默认目录。禁止代理查看或修改存档。
- profile 与游戏目录进行隔离检查；目录状态可能在检查后发生变化，隔离检查不是文件系统事务。
- 子进程参数包含原生窗口、DX12、存储、网络和文件系统限制；宿主设置 `MOLEHERO_PARENT_HWND`、`MOLEHERO_PANIC_LOG` 和日志级别。实际行为以源码及构建的运行时为准。
- 宿主路径与 WebView2 离线夹具说明见 [宿主测试](../launcher/client/tests/README.md)；修改 UI 或路径逻辑时按规范执行。离线夹具不代表真实游戏、联机或画质验证。
