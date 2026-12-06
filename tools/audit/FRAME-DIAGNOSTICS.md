# 帧诊断对照

先确认两个 EXE 的运行时 SHA，并按 [运行时兼容跟踪](../../docs/runtime-compatibility.md) 的相同路线采样。运行日志追加写入，每次运行前后记下时间；将每个场景保持足够长，使每个阶段至少输出两个完整窗口。一次只运行一个客户端。不要把多次启动放进一个区间：player_id 在新进程中会重新编号。

`host.log` 是 UTF-16LE、时间为本地时间；用 PowerShell 检查对应启动行的 `runtime-sha256`，再按同一台机器的时区记录场景开始和结束时间。`ruffle.log` 中的时间戳为 UTC。不要仅凭日志文件名或 `player_id` 判断版本；版本需要人工核对，脚本不验证它。

在仓库根目录对单次运行、单个稳定场景执行：

```powershell
pwsh -NoProfile -File tools/audit/summarize-frame-diagnostics.ps1 `
  -LogPath "$env:LOCALAPPDATA/MoleHeroRuffle/Desktop/cache/log/ruffle.log" `
  -Start '2026-12-06T18:30:00+08:00' -End '2026-12-06T18:34:00+08:00'
```

修改时间为实际观测值并显式附时区；区间包含开始、不含结束。脚本分别按 player 和阶段汇总，自动跳过每组首个窗口（可能混入前一场景），以及记录过丢弃样本的窗口；显示被跳过和无法解析的数量。`-AsJson` 可输出机器可读结果。两次运行分别执行并比较同名阶段：均值按样本数加权，`median_window_p95_ms` 是各窗口 p95 的中位数，不是全部样本的 p95；`max_ms` 是被纳入窗口中的最大值。没有窗口时延长场景，不填零。

直接比较两次单场景区间（可指定同一个追加日志文件或两个文件；先从汇总结果确认每次运行的 player_id）：

```powershell
pwsh -NoProfile -File tools/audit/compare-frame-diagnostics.ps1 `
  -BeforeLog "$env:LOCALAPPDATA/MoleHeroRuffle/Desktop/cache/log/ruffle.log" `
  -BeforeStart '2026-12-06T18:30:00+08:00' -BeforeEnd '2026-12-06T18:34:00+08:00' -BeforePlayerId 1 `
  -AfterLog "$env:LOCALAPPDATA/MoleHeroRuffle/Desktop/cache/log/ruffle.log" `
  -AfterStart '2026-12-06T18:40:00+08:00' -AfterEnd '2026-12-06T18:44:00+08:00' -AfterPlayerId 1
```

替换示例时间和 player_id。均值变化百分比为正表示耗时增加，为负表示降低；缺少阶段或旧值为零时不计算变化。窗口数少、丢弃样本或场景不一致时不宜推断收益。JSON 同时输出样本数和两侧最大值。

这些数字是带诊断开销的 CPU 墙钟时间；阶段可能重叠，不应相加，既不是实际帧率也不是 GPU 耗时。切图耗时、战斗帧率、CPU/内存、画面和崩溃仍需独立记录。只分享必要的汇总，原始日志可能含账号、路径或网络信息。

## CPU 和内存采样

在游戏已经由用户启动、进入待测场景后，用任务管理器查桌面客户端的 PID，在仓库根目录运行：

```powershell
pwsh -NoProfile -File tools/audit/sample-client-resources.ps1 `
  -RootProcessId 12345 -DurationSeconds 120 -OutputPath ./build/perf-before.csv
```

将 PID 和文件名替换为实际值，另一版本使用单独文件（如 `perf-after.csv`），结束对照后删除一次性 CSV。默认每秒采样一次，已有文件不会被覆盖，确需复用时显式加 `-Force`。运行结束会显示 CPU 均值及内存峰值，CSV 带 UTC 时间、进程数、各样本的 CPU 和内存；目标提前退出时会说明。不要把含个人信息的目录路径发布出去。

CPU 按进程树累计时间计算，总均值按实际采样间隔加权；100% 代表一个逻辑核心，可能超过 100%；新出现或采样间隙结束的进程会使 CPU 低估。内存列分别为工作集和私有提交量的进程合计；共享工作集可能重复计数，既不是系统总内存也不是显存。WebView2 可能复用不属于该进程树的共享进程。不同版本请保持采样时长、窗口、路线和后台负载相近，并单独记录显存、画质和帧率。

离线回归：

```powershell
pwsh -NoProfile -File tools/audit/test-frame-diagnostics.ps1
pwsh -NoProfile -File tools/audit/test-client-resources.ps1
```
