# 桌面端迭代 SOP（一页极速循环）

桌面宿主（`launcher/client/`）迭代专用。引擎源码（`desktop/`、`core/`、`render/` 等）位于同级独立仓 `../new-ruffle`，本仓负责宿主快速迭代；涉及 Rust 运行时的改动经 `mh.ps1 deliver -LocalBuild` 跨仓编译（共享 Cargo 缓存仍在本仓 `build/`，由 `Get-MhRuffleRepo` 解析引擎仓）。先读 [活体交接单](../HANDOFF.md) §1–§2，再按本页执行；轮次数字只认 [轮次台账](../ROUNDS.md)。

## 标准极速循环（~15 秒宿主迭代）

```powershell
pwsh -NoProfile -File tools/mh.ps1 test -HostTests        # 三套并行：路径守卫 / 导航夹具 / 多开协议 124 项
pwsh -NoProfile -File tools/mh.ps1 deliver -RunTests      # 复用运行时增量交付（嵌入资源变化自动重配，无需 -Clean）
pwsh -NoProfile -File tools/mh.ps1 deliver -LocalBuild -RunTests -DeliverName 'molehero-feat-r<N>-<YYYYMMDD>.exe'  # 运行时迭代专用
```

- 只改 UI/宿主C++：前两行即可；改 `desktop/`/`core/`/渲染层才加 `-LocalBuild`。
- 改 `tools/mh/` 后必跑 `mh.ps1 test -Scripts`；程序化改 `.rs` 后怀疑缓存旧二进制时 `test -Changed -TouchChanged`（仅 `.rs`）。
- 交付独立文件名、绝不覆盖旧 EXE；登记字节/EXE SHA/运行时 SHA 到 ROUNDS 并同步 HANDOFF §1。

## 硬不变量清单（已踩坑，勿重犯）

| 主题 | 不变量 | 出处轮次 |
|---|---|---|
| 视口几何 | 游戏视口恒 990×560；导航夹具用 `Scale(3)+Scale(618)` 动态高度；125%/175% DPI 下条带按 `scaleX/scaleY` 等比缩放（291×840 / 339×980） | FEAT-R8 起 |
| 侧栏滑移 | 滑移期冻结视口上报 + 2px 死区；收起态紧贴 990×560 零余白；去 `SS_WHITERECT` 防闪烁 | FEAT-R8 |
| 条序 | 规范条序为全局唯一真值：宿主按连接序维护 canon 列表，101/102/断开后紧跟 117 重排；`panelSlotIndex` = canon 下标，头像直用该下标，禁止本地压缩 rank | FEAT-R14 |
| 头像文字侵扰 | 101 回传置空 `userNick`（`StripNickForPanelEcho`），宿主快照/UI 保留真昵称；头像 x_rel=96 三层防线（预清区/连通域/硬切面同边界） | FEAT-R12/R14 |
| 末条底框 | `innerB` 中心外扫硬钳 `<= barY+53`，绝不吞入末条下方棕底框；羊皮纸底色逐行采样，面板背景≠条内背景 | FEAT-R14 |
| 头像来源守卫 | 仅 `loginState == ENTERED_MAP(1)` 的来源会话可写头像；非来源窗口不得覆写已有签名匹配头像（防 1 号白板覆盖）；缓存目录版本递增隔离（当前 `avatars-v7`） | FEAT-R13/R14 |
| 定时器 | ID `< kTimerBase(100)`：95 省运存对账（250ms，脏时启停）/ 96 冻结期视口补发 / 97 音频轮询 / 98 头像采集 / 99 侧栏动画；新增必须 <100 且登记于此 | FEAT-R14 |
| 运行时复用 | `a54c10a1…`（FEAT-R7）为当前复用运行时；Rust 运行时源码改动必须 `-LocalBuild` 并登记新 SHA | FEAT-R7 |
| 账号存储 | 126-129 无损保 `pwd` 写盘（原子写/BOM 容忍）；空路径安全禁用，离线测试只许临时目录，严禁触碰真实 `%APPDATA%` | FEAT-R13 |
| 清理铁律 | 永不删共享缓存（四大固定路径）、`saves/SharedObjects/config/views`、`runtime/native`、`artifacts/MoleHeroDesktop.exe`、最新交付 EXE | gc 白名单 |

## 故障速判

- 登录页卡住：先查 127 是否带 uint32 LE 长度、101 是否带 uint8 记录数（FEAT-R2 血泪）。
- 头像串位/变白板：查 117 是否紧跟 101/104、来源 `loginState` 是否为 1、缓存是否旧版本目录。 
- 改 UI 后交付仍是旧页面：查 `Test-MhCmakeReuse` 嵌入新鲜度（`.rc` 首行 SHA 与磁盘一致才允许复用），不要先怀疑浏览器缓存。
- `-Changed` 报错未加载：必须经 `mh.ps1` 入口运行，禁止直接 dot-source `tools/mh/*.ps1` 分层文件。

