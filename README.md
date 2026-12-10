# MoleHero Ruffle Desktop

基于 **Ruffle Desktop v0.8.0** 与 **C++20 WebView2** 桌面宿主构建的《摩尔勇士》现代单 EXE 启动器。将 `MoleHeroDesktop.exe` 放入原客户端目录即可自动加载同目录 `Client.swf`，支持原生 TCP 联机并复用既有存档目录。

采用**双仓架构**：本仓维护 MoleHero 桌面宿主（`launcher/client/`）、工具链（`tools/mh.ps1`）与文档；定制 Ruffle v0.8.0 引擎源码位于同级独立仓 `../new-ruffle`（可用 `MOLEHERO_RUFFLE_ROOT` 覆盖路径），双仓共用本仓 `build/` 下的共享 Cargo 缓存（`build/ruffle-cargo-home`、`build/ruffle-final-fresh-check`，绝对路径保持不变）。构建/测试经 `mh.ps1` 自动跨仓编排（`Get-MhRuffleRepo` 解析引擎仓，`provenance.json` 双仓记录）。

## 新会话 30 秒速览

1. **动手前先读规则**：[AGENTS.md](AGENTS.md) 是硬约束（不启动游戏/运行时、不碰存档、不扫描 `build/`）。
2. **一条命令看现状**：`pwsh -NoProfile -File tools/mh.ps1 report` —— 最近会话的分阶段指标会与 [R6 基线](docs/ROUNDS.md) 自动对比。
3. **先核对版本再谈问题**：实机反馈第一时间比对 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\host.log` 里的 `runtime-sha256` 与 [运行时兼容基线](docs/runtime-compatibility.md)。

## 当前交付基线（R6）

| 项 | 值 |
|---|---|
| 提交 | `08e828b908084df841264489d3c0446dfcb5502e` |
| 客户端目录产物 | `molehero-opt-r6-20261208.exe` |
| 字节数 | **28,995,584** |
| EXE SHA-256 | `01842a40a7fac6ed1493cf691f2ea44a92eb1174d58322094888ef0b842f32b6` |
| 内嵌运行时 SHA-256 | `7366c41ca89c050f4a50cc06086971700df12dba76dc4bba6ce73ebf790582cd` |
| 实机会话 | 23:32:24–23:38:55，391 s，退出码 0，**0 panic** |
| 关键结果 | `render_total` 均值 3.898 ms（p99 7.467）、`render_record` 1.235 ms、`wgpu_submit` 0.322 ms、整段慢帧密度 11.5 ms/s（较 R3 降约 48%）、私有内存斜率 0.284 MiB/s |
| 验证边界 | 托管编译 + 5 项 PE 内嵌资源校验 + 12 项原版输入基线；**实机画质与联机稳定性仍由用户验证** |

完整的轮次、提交、SHA 与逐项指标见 **[docs/ROUNDS.md](docs/ROUNDS.md)**（唯一权威台账）。

## 日常命令

```powershell
pwsh -NoProfile -File tools/mh.ps1 report              # 一键跨轮回归报告（对比当前基线）
pwsh -NoProfile -File tools/mh.ps1 logs -AllSessions   # 会话级日志解析
pwsh -NoProfile -File tools/mh.ps1 test -Changed       # 按改动范围选测试子集
pwsh -NoProfile -File tools/mh.ps1 deliver -LocalBuild -DeliverName 'molehero-opt-r7-20261209.exe'
pwsh -NoProfile -File tools/mh.ps1 gc -Keep 2          # 清理缓存并轮转历史交付产物
```

参数、环境变量与缓存契约见 [开发指南](docs/development.md)。

## 仓库分层

| 目录 / 文件 | 用途 | Git / 清理 |
|---|---|---|
| [AGENTS.md](AGENTS.md) | 硬性规则、红线与日常入口 | 跟踪 |
| [README.md](README.md) | 项目入口与当前基线 | 跟踪 |
| [docs/](docs/development.md) | 项目文档：开发、轮次、兼容、宿主、工作流 | 跟踪 |
| [docs/ROUNDS.md](docs/ROUNDS.md) | **轮次台账**：提交、产物 SHA、实测指标、回退教训、路线图 | 跟踪 |
| [docs/workflows/](docs/workflows/frame-diagnostics.md) | 可复现流程：帧诊断与跨轮回归 | 跟踪 |
| [docs/upstream/](docs/upstream/avm2-verifying-optimizing.md) | **上游 Ruffle 原始文档**（AVM2 验证/优化、Fuzzing），非本项目改动 | 跟踪 |
| [docs/archive/](docs/archive/README.md) | 历史阶段文档与早期流水账，仅作溯源 | `.gitignore` 本地归档 |
| [docs/as3-reference/](docs/as3-reference/README.md) | 原版 SWF 定点反编译证据 | `.gitignore` 只读证据 |
| [docs/audit-data/](docs/audit-data/README.md) | 原版客户端静态清单、TSV 统计与输入基线 | `.gitignore` 只读数据 |
| [launcher/client/](launcher/client/README.md) | WebView2 C++20 宿主、HTML UI 与离线导航夹具 | 跟踪 |
| [tools/](docs/development.md) | 统一入口 `mh.ps1` 与 `mh/` 模块、perf、tests、fixtures、audit | 跟踪 |
| `../new-ruffle/`（同级独立仓） | 定制 Ruffle v0.8.0 引擎源码（core/render/desktop/web 等 workspace、CI 工作流与宿主协议实现） | 独立仓跟踪，本仓不复制源码 |
| `runtime/` `artifacts/` `build/` | 活跃原生运行时、最新单 EXE、MSVC CMake 编译目录 | `.gitignore` 本地产物，**不扫描、不提交** |

## 文档导航

- [AGENTS.md](AGENTS.md) — 红线规则与日常入口
- [docs/development.md](docs/development.md) — 命令、环境变量、命名规范、缓存契约
- [docs/ROUNDS.md](docs/ROUNDS.md) — 轮次台账与下一阶段瓶颈
- [docs/runtime-compatibility.md](docs/runtime-compatibility.md) — 兼容问题、实机会话与证据边界
- [docs/desktop-webview2-client.md](docs/desktop-webview2-client.md) — 宿主协议、PE 资源、日志路径
- [docs/workflows/frame-diagnostics.md](docs/workflows/frame-diagnostics.md) — 帧诊断与跨轮回归流程
- [docs/engineering-review.md](docs/engineering-review.md) — 工程评审检查表
