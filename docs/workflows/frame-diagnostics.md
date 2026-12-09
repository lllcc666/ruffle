# 帧诊断与跨轮回归

本流程把运行日志转成可比较的分阶段 CPU 墙钟指标，用于同一台机器、同一路线、同一场景下的版本对照。它**不是**帧率、GPU 耗时或显存峰值的替代品；结论须与实机画面和用户反馈合并判断。轮次与历史基线见 [轮次台账](../ROUNDS.md)。

## 前置条件

1. 先确认被测 EXE 的运行时 SHA-256，并与 [运行时兼容基线](../runtime-compatibility.md) 记录一致；脚本不验证版本，只解析日志。
2. 一次只运行一个客户端。日志追加写入，运行前后记下时间。
3. 每个场景保持足够长，使每个阶段至少输出两个完整窗口。
4. 不要把多次启动放进同一区间：`player_id` 在新进程中会重新编号。

`host.log` 是 UTF-16LE、时间为本地时间；先检查对应启动行的 `runtime-sha256`，再按同一台机器的时区记录场景开始与结束时间。`ruffle.log` 中的时间戳为 UTC。不要仅凭日志文件名或 `player_id` 判断版本，版本需要人工核对。

## 一键跨轮报告

日常优先使用统一入口；`report` 读取最近会话、按阶段汇总，并与已保存基线做同名阶段差异，免去多次手跑脚本：

```powershell
pwsh -NoProfile -File tools/mh.ps1 report -Last 3
pwsh -NoProfile -File tools/mh.ps1 report -Timeline
pwsh -NoProfile -File tools/mh.ps1 report -Session 2 -Baseline r6-08e828b9 -Json
```

基线存放于 `tools/perf/baselines/<轮次>-<提交前 8 位>.json`，当前权威基线为 `tools/perf/baselines/r6-08e828b9.json`。未指定 `-Baseline` 时使用最近一次交付的基线。

R8/R9/R9.1 新增的结构化字段——`GPU live`、`Private VM`、`gc_debt`、`evicted_*`（如 `evict_scans`、`evicted_shapes/bitmaps`）与图形后端选择结果——已由 `mh.ps1 logs` / `mh.ps1 report` 原生解析输出，**彻底无需手工 grep `ruffle.log`**，也不要手写 UTF-16LE 临时解析。字段缺失时按 [轮次台账](../ROUNDS.md) 规则写 `— 未留存`，不得倒推。

## 单次区间汇总

仅当需要自定义区间、且一键命令不覆盖时，对单个稳定场景执行原汇总脚本；日常分析直接用上节 `report -Last 3` / `-Timeline`：

```powershell
pwsh -NoProfile -File tools/perf/summarize-frame-diagnostics.ps1 `
  -LogPath "$env:LOCALAPPDATA/MoleHeroRuffle/Desktop/cache/log/ruffle.log" `
  -Start '2026-12-08T23:30:00+08:00' -End '2026-12-08T23:34:00+08:00'
```

修改时间为实际观测值并显式附时区；区间包含开始、不含结束。脚本分别按 player 和阶段汇总，自动跳过每组首个窗口（可能混入前一场景），以及记录过丢弃样本的窗口；显示被跳过和无法解析的数量。`-AsJson` 输出机器可读结果。

两次运行分别执行并比较同名阶段：均值按样本数加权，`median_window_p95_ms` 是各窗口 p95 的中位数，不是全部样本的 p95；`max_ms` 是被纳入窗口中的最大值。没有窗口时延长场景，不要填零。

## 两次区间直接比较

可指定同一个追加日志文件或两个文件；先从汇总结果确认每次运行的 `player_id`：

```powershell
pwsh -NoProfile -File tools/perf/compare-frame-diagnostics.ps1 `
  -BeforeLog "$env:LOCALAPPDATA/MoleHeroRuffle/Desktop/cache/log/ruffle.log" `
  -BeforeStart '2026-12-08T23:30:00+08:00' -BeforeEnd '2026-12-08T23:34:00+08:00' -BeforePlayerId 1 `
  -AfterLog "$env:LOCALAPPDATA/MoleHeroRuffle/Desktop/cache/log/ruffle.log" `
  -AfterStart '2026-12-08T23:40:00+08:00' -AfterEnd '2026-12-08T23:44:00+08:00' -AfterPlayerId 1
```

替换示例时间和 `player_id`。均值变化百分比为正表示耗时增加，为负表示降低；缺少阶段或旧值为零时不计算变化。窗口数少、丢弃样本或场景不一致时不宜推断收益。JSON 同时输出样本数和两侧最大值。

这些数字是带诊断开销的 CPU 墙钟时间；阶段可能重叠，不应相加，既不是实际帧率也不是 GPU 耗时。切图耗时、战斗帧率、CPU/内存、画面和崩溃仍需独立记录。只分享必要的汇总，原始日志可能含账号、路径或网络信息。

## CPU 与内存采样

游戏由用户启动并进入待测场景后，用任务管理器查桌面客户端的 PID，在仓库根目录运行：

```powershell
pwsh -NoProfile -File tools/perf/sample-client-resources.ps1 `
  -RootProcessId 12345 -DurationSeconds 120 -OutputPath ./build/perf-before.csv
```

将 PID 和文件名替换为实际值，另一版本使用单独文件（如 `perf-after.csv`），结束对照后删除一次性 CSV。默认每秒采样一次，已有文件不会被覆盖，确需复用时显式加 `-Force`。运行结束会显示 CPU 均值及内存峰值，CSV 带 UTC 时间、进程数、各样本的 CPU 和内存；目标提前退出时会说明。不要把含个人信息的目录路径发布出去。

CPU 按进程树累计时间计算，总均值按实际采样间隔加权；100% 代表一个逻辑核心，可能超过 100%；新出现或采样间隙结束的进程会使 CPU 低估。内存列分别为工作集和私有提交量的进程合计；共享工作集可能重复计数，既不是系统总内存也不是显存。WebView2 可能复用不属于该进程树的共享进程。不同版本请保持采样时长、窗口、路线和后台负载相近，并单独记录显存、画质和帧率。

## 离线回归

```powershell
pwsh -NoProfile -File tools/mh.ps1 test -Scripts
pwsh -NoProfile -File tools/tests/test-frame-diagnostics.ps1
pwsh -NoProfile -File tools/tests/test-client-resources.ps1
```

`mh.ps1 test -Scripts` 依次运行 `tools/tests/` 下的三个脚本；单独运行用于只改解析逻辑时的快速回归。

## 与轮次台账的关系

每轮采样结束后，按 [轮次台账](../ROUNDS.md) 的登记规则补一行：轮次、提交、会话时段与时长、产物 SHA、各阶段 mean/p95/p99/max、慢帧密度、内存首末值与斜率。缺失字段写 `— 未留存`。**没有登记窗口与 `player_id` 的数值不得写入台账。**
