# 项目维护规范

本仓维护 MoleHero 宿主、工具链与文档；定制 Ruffle v0.8.0 引擎源码位于同级独立仓 `../new-ruffle`（可用环境变量 `MOLEHERO_RUFFLE_ROOT` 覆盖其路径，由 `Get-MhRuffleRepo` 解析）。桌面端是 `launcher/client/` 的 C++20 WebView2 宿主，运行时、页面和许可证内嵌 EXE。新对话先读 [活体交接单](docs/HANDOFF.md) 并跑 `mh.ps1 handoff`，找代码查 [架构总索引](docs/ARCHITECTURE_MAP.md)；详见 [开发指南](docs/development.md)、[轮次台账](docs/ROUNDS.md)、[帧诊断工作流](docs/workflows/frame-diagnostics.md) 与 [桌面端迭代 SOP](docs/workflows/desktop-iteration.md)。

## 新对话 / 中断续跑（10 秒冷启动）

- 先读 `docs/HANDOFF.md` 并跑 `pwsh -NoProfile -File tools/mh.ps1 handoff`；其 §1 为当前状态唯一活体源。
- 找代码先查 `docs/ARCHITECTURE_MAP.md`，不要盲扫仓库；分析日志直接跑 `mh.ps1 report -Last 3 -Timeline` 或 `mh.ps1 logs`，禁止手工 grep `ruffle.log`。
- 严禁重踩 `docs/HANDOFF.md` §3 已证伪禁区；路线与下一步以其 §4 为准，数字以 `docs/ROUNDS.md` 为准。

## 日常入口

```powershell
pwsh -NoProfile -File tools/mh.ps1 handoff
pwsh -NoProfile -File tools/mh.ps1 report
pwsh -NoProfile -File tools/mh.ps1 logs
pwsh -NoProfile -File tools/mh.ps1 test -Changed
pwsh -NoProfile -File tools/mh.ps1 deliver -LocalBuild -DeliverName 'molehero-opt-r<N>-<YYYYMMDD>.exe'
pwsh -NoProfile -File tools/mh.ps1 gc -Keep 2
```

- 批量修改后统一安排测试；只运行受改动影响的离线测试。用户限制构建或测试时以用户要求为准。
- 不修改原游戏文件、协议或画质；不启动游戏、Ruffle、连接游戏服务器，不查看 SharedObjects、账号或密码。
- 交付使用独立文件名，绝不覆盖已有 EXE；输出路径、字节、SHA-256，EXE 落地即完成，不追加无关检查。交付后在 [轮次台账](docs/ROUNDS.md) 登记提交、字节、EXE SHA 与运行时 SHA，缺失字段写 `— 未留存`，不得倒推。
- 日志先核对 host 运行时 SHA，再核对 panic 和 Ruffle；使用 `mh.ps1 logs`，禁止手写 UTF-16LE 临时解析。日志可能有敏感信息，输出前脱敏。
- 使用 `mh.ps1 env` 或 `test` 导入开发环境，禁止临时手拼 vcvars64 引号；不得扫描 `build/` 做排查。
- 固定复用 `RUSTUP_HOME=$env:TEMP/ruffle-pool-UJ6wZSZ6/rustup`、`CARGO_HOME=build/ruffle-cargo-home`、`CARGO_TARGET_DIR=build/ruffle-final-fresh-check`、`D:/Rust/.cargo/bin` 和 `build/desktop-de2bf33f`；共享 Cargo 缓存保留在本仓 `build/` 下由双仓共用（绝对路径字节不变），引擎仓默认 `../new-ruffle`（`MOLEHERO_RUFFLE_ROOT` 可覆盖），禁止在引擎仓另建平行缓存。
- 不创建平行缓存或源码副本（引擎源码仅 `../new-ruffle` 一份）；保留共享缓存和官方基线。一次性脚本、截图、日志和 ZIP 用后清理；可复用夹具纳入正式目录。
- 本地状态和制品不提交：`build/`、`runtime/`、`artifacts/`、`tools/ffdec/`、`tools/dependencies/`、`docs/audit-data/`、`docs/as3-reference/`。
- `provenance.json` 记录双仓提交（ `recipe_commit`/`ruffle_commit` 锚引擎仓、`molehero_commit` 锚本仓）、脏树、工具链和 SHA；有未提交改动时提交号不代表完整源码。旧 Actions 来源记录仍受支持。`mh.ps1 build -CheckReuse` 的复用判定只看引擎仓 commit/dirty，本仓脏树不再使 runtime 复用失效。
- 变更 UI 或宿主路径相关代码时交付前加 `-RunTests`；按需用 `-VerifyGameInputs` 核对 12 项原版输入。
- 区分源码分析、离线测试和用户实机验证。游戏原为 25 FPS，锁定 30 FPS 的时序影响须由用户验证。
- 有明确授权时才提交或推送；不要在仍需人工核验的任务中提前提交。

## 阶段收尾与防中断纪律

- 每完成一个里程碑（测试收绿 / EXE 交付 / 实机复盘）必须同步更新 `docs/HANDOFF.md` §1 快照与待决事项，再结束回合。
- 程序化修改 `.rs` 后若怀疑 Cargo 复用旧测试二进制，测试命令加 `-TouchChanged`（仅针对 `.rs` 文件；双仓下优先在 `../new-ruffle` 解析路径，找不到再回退本仓）；宿主单测直接跑 `mh.ps1 test -HostTests`（三套并行）；增量交付已自动感知嵌入资源与 `CMakeLists.txt` 变化，无需手动 `-Clean`。桌面端迭代硬不变量见 [桌面端迭代 SOP](docs/workflows/desktop-iteration.md)。
- 修改 `tools/mh/` 后必跑 `mh.ps1 test -Scripts`。
