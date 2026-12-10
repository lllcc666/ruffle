# 轮次台账（R1–R9.1、UI-R1、FEAT-R1、FEAT-R2、FEAT-R3、FEAT-R4、FEAT-R5、FEAT-R6、FEAT-R7、FEAT-R8、FEAT-R9、FEAT-R9b、FEAT-R10、FEAT-R11、FEAT-R12、FEAT-R13、FEAT-R14、FEAT-R15、FEAT-R16、FEAT-R17、FEAT-R18、FEAT-R19、FEAT-R20、FEAT-R21、FEAT-R22、FEAT-R23）

本文件是交付轮次、提交、产物 SHA 与实测指标的**唯一权威台账**。任何性能结论必须先在此登记对应轮次、运行时 SHA 与采样窗口，否则只算临时观察。指标口径与复现方法见 [帧诊断工作流](workflows/frame-diagnostics.md)；问题与证据边界见 [运行时兼容基线](runtime-compatibility.md)。

> 全部数据来自本机同一客户端、同一路线的人工实机会话；数值为**带诊断开销的 CPU 墙钟时间**，阶段可重叠、不可相加，既不是帧率也不是 GPU 耗时。

## 1. 轮次与产物

| 轮次 | 提交 | 会话时段（北京时间） | 时长 | 交付 EXE | 字节 | 运行时 SHA-256 | EXE SHA-256 |
|---|---|---|---|---|---|---|---|
| R1 | `13672642` + 脏树（`source_dirty: true`） | 17:09:55–17:12:54 | 179 s | `molehero-opt-20261208.exe` | 28,669,952 | `f57cda61e491be75e9f93ee326b333f73f20e2632c6370b0166822732705617a` | — 未留存 |
| R2 | `5c8ec9ae` | 20:16–20:18 | 132 s | `molehero-opt-r2-20261208.exe` | 28,597,248 | — 未留存 | — 未留存 |
| R3 | `ab2600ab` | 21:18:57–21:21:49 | 172 s | `molehero-opt-r3-20261208.exe` | 28,965,376 | `72e02930…`（仅留存前缀） | — 未留存 |
| R4 | `a81cbc1356b0a116c2849a8df51ee1a8e216adaa` | 22:08:04–22:10:15 | 131 s | `molehero-opt-r4-20261208.exe` | 28,968,960 | `aa540413673316f8507d895f772b9dd3d2be8419e316cea4a4d60f78b2f85c76` | `dfdc4a6babcbf4fb33a9b8d461259686f93f970bf7570d750c320a25bfa32549` |
| R5 | `35b1992257b40818e5ff6e441bc8bf6c6978b2ea` | 22:53:33–22:54:44 | 71 s | `molehero-opt-r5-20261208.exe` | 28,969,472 | `960c0a5413dbca0563c8ee9c1a53a78ee79b66bf6856db87729013f9db9977c6` | `6e3efd1d4407c0115cda08afe4aed59e18a84e4ab486b7d4e353e591db5037e8` |
| **R6（当前基线）** | `08e828b908084df841264489d3c0446dfcb5502e` | 23:32:24–23:38:55 | **391 s** | `molehero-opt-r6-20261208.exe` | **28,995,584** | `7366c41ca89c050f4a50cc06086971700df12dba76dc4bba6ce73ebf790582cd` | `01842a40a7fac6ed1493cf691f2ea44a92eb1174d58322094888ef0b842f32b6` |
| R8 | `f923a1f3847138b592d8aa62aad3dd4490d07c48` + 脏树（`source_dirty: true`，交付时 17 个文件，后演进为与 R9/R9.1 累计 25 个文件，未提交） | 2026-12-09 18:25:49–18:27:06 +08:00 | 77 s（单点采样 @63 s） | `molehero-opt-r8-20261209.exe` | 29,070,336 | `b2545cb69fb73d94fb69e14d18909413abbf670f6aacd5bd409bb3ed0528bc98` | `4afce1a2f2a2b69f52775702eab9c110f1992cda30938ef0b280dbdfe1ea1d41` |
| R9 | `f923a1f3847138b592d8aa62aad3dd4490d07c48` + 脏树（`source_dirty: true`，25 个文件未提交） | 2026-12-09 18:57:56–19:00:38 +08:00 | 162 s（2 点采样 @64 s/124 s） | `molehero-opt-r9-20261209.exe` | 29,078,016 | `2d7f515a9af449be4d4a17c42778fb6103160245fe4906a115d2ddde22aad155` | `798038645ec1847e8909fda8516d8ec796037bf9b08f69a3445b498e7879097c` |
| R9.1 | `f923a1f3847138b592d8aa62aad3dd4490d07c48` + 脏树（`source_dirty: true`，25 个文件未提交） | 2026-12-09 19:45:01–19:47:26 +08:00 | 145 s（2 点采样 @63 s/124 s） | `molehero-opt-r9.1-20261209.exe` | 29,097,984 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `4db585eaa27d33b8cdfce55b3f84790eac1f3e41947d9e29828685f09cb8b59c` |
| UI-R1（桌面端 UI 改造版，非性能轮次） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` 4 文件 + `docs/HANDOFF.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-ui-r1-20261209.exe` | 29,102,592 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `3bdcc2c70ad7b8b04d70607661d137a893727ae702a49beaffcae720c752863a` |
| FEAT-R1（桌面端 UI v2 + 原生 MultiClients 多开功能版，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` + `tools/mh/test.ps1` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r1-20261209.exe` | 29,254,656 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `0a8918f630eaa4a32abd589d1ac3f65d78328bcef23cf9eca4a6356427a1ab39` |
| FEAT-R2（FEAT-R1 登录停滞热修版：127 长度前缀 + 101 记录数前缀，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r2-20261209.exe` | 29,255,680 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `e8210889df7075f6f06274ca0547087a19451b6f296cf42d44db902966c5921a` |
| FEAT-R3（FEAT-R2 热修：MapPeerPid 回环端口方向对调，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r3-20261209.exe` | 29,255,680 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `ddc71b000f1bddbaca8e6f1e52e33e59db4fcc98ef4878afe36606f38e15e731` |
| FEAT-R4（UI v3 高易用重构 + 多开头像，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r4-20261209.exe` | 29,256,704 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `7d6f33fadf0a6c0c01baceddbcb10ff4659a4f76ad6442dd4665137f7283a6b7` |
| FEAT-R5（UI v3 打磨：真实摩尔头像 + 收起去闪烁 + 特效缓动，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r5-20261209.exe` | 29,258,240 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `ee45be76a9d479e4a09d9c6bd9c0db5dd443eaa1b8c8445aff28fd8c72292414` |
| FEAT-R6（UI v4：真实游戏装扮头像采集 + 右侧零闪烁滑移抽屉 + Fluent 动效统一，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用既有已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r6-20261209.exe` | 29,281,280 | `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e` | `e8a8e149535675c6bb8a0568808daa0b518a9f3b2e422d95cec100795440f98c` |
| FEAT-R7（原版正面装扮摩尔像条带读回：面板右移离屏渲染 + 按需区域读回 + 四邻域透明去底 + WIC 透明 PNG，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ `-LocalBuild` 基于宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，`render/wgpu` + `desktop` + `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；新编译原生运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r7-20261209.exe` | 29,287,936 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `ac34291912d07b23f4fe0dc0314915161a4d477a8f2c6dba3f0b793425445088` |
| FEAT-R8（侧栏冻结防闪 + DPI 物理几何根治 + 原版正面装扮像连通域去残框紧致裁剪，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r8-20261209.exe` | 29,293,056 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `c8b9109bfbb2fb27dfdcd9d432d601dcff18b90772295a7468200e808f1c8531` |
| FEAT-R9（头像只留最大连通域清除左竖线与帽顶绿边 + 缓存 avatars-v3 + 60px 头像框三行卡片布局去绝对定位遮挡，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r9-20261209.exe` | 29,293,568 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `6fa590d09cb20249f50b56893f7b7242e94f88a7a8c2fd4f9d457aed4aff126a` |
| FEAT-R9b（头像处理 alpha 快照防污染：多轮快照绿边清理 + 柔化邻接读快照，承接 FEAT-R9 最大连通域与三行卡片，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时；R9 原 EXE 保留未覆盖） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r9b-20261209.exe` | 29,294,592 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `16ede6960ed4079486d3fa06e03172ecabc7345f46988bd992fbce4f4b4d19ad` |
| FEAT-R10（头像分区洪泛防啃领口/帽顶 + 放宽裁切 65×54/57 + 缓存 avatars-v4 + 卡片图标按钮居中修复，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r10-20261209.exe` | 29,295,616 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `9cf1fb82a8f510b417b2a365911991893ef499f62e6b16f8316b92c8c2e24c05` |
| FEAT-R11（头像质变：自标定内框 + 逐行底色洪泛 + 空间连通域分离 + 线性去色溢 Alpha Matting + 内孔填充，72×56 黄金框自适应 fit，缓存 avatars-v5；两真图×四档 DPI 真机函数递归验证 8/8，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r11-20261209.exe` | 29,308,928 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `73dff5f8136e07a5308f206519ba3f381ca312703df637d588415feb33b328cc` |
| FEAT-R12（治本：101 回传置空 userNick 消右对齐文本左侵 + 头像 x_rel=96 统一边界三层防线 + 缓存 avatars-v6，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r12-20261209.exe` | 29,310,976 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `645294f4e62178141e5a59d43e46b09bf02a837fe9275b6af034ec63193693cd` |
| FEAT-R13（原版 Users.json 无损接入 126-129 全链路 + 一次性清 Ruffle 旧登录存档 + 头像采集 loginState 门控防白板覆盖 + 纯透明无框头像，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r13-20261209.exe` | 29,353,984 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `da3cd4d3bb1f4b6dd83ee96e02283bf5fc0b0c12daed60633f3bac4bdbf2b6ee` |
| FEAT-R14（规范条序 117 重排根治头像串位 + 末条底框硬钳防压扁 + 标题栏全域拖动 + WASAPI 按 PID 静音后台窗口并设开关，缓存 avatars-v7，非性能轮次，不纳入性能基线对照） | `f923a1f3847138b592d8aa62aad3dd4490d07c48`（运行时配方提交）+ 宿主 HEAD `37b357ce85d0151addd016cf12913c91daf91e18` 脏树（`source_dirty: true`，仅 `launcher/client/` + `docs/HANDOFF.md`、`docs/ROUNDS.md` 未提交；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r14-20261209.exe` | 29,354,496 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `b395f0bf73d3d07ed9f19cda1f4aeff7b5bcfec216835c053a32aac72035f0c0` |
| FEAT-R15（124/125 换水晶/变身卡同步加固 + 12B 线解析与补发缓存 + 快捷控制 + `bgCpuSave` 唤醒修复 + `multiclients.log` 脱敏诊断日志，非性能轮次，不纳入性能基线对照） | `61493630` + 脏树（`source_dirty: true`，未提交改动；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r15-20261210.exe` | 29,429,760 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `8eb60023385e5593a9b5caae92882d1113f8a5f5e346f022311dd992e640ed72` |
| FEAT-R16（摩尔勇士 7 帧主题图标接入与逐帧 SHA 校验 + 单实例/PID/冻结视口/首声静音/Users.json 损坏保护/WriteLog 锁外刷盘/pendingLeaderPid 超时等 P1–P3 修复 + 现代摩尔勇士 Fluent UI 与微动效/特效升级，非性能轮次，不纳入性能基线对照） | `61493630` + 脏树（`source_dirty: true`，未提交改动；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r16-20261210.exe` | 29,525,504 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `1e42da127b490028f2fe39b2c4d988b440c802b440c8e71f6f27ee46af6f5636` |
| FEAT-R17（侧栏收起/展开相对宽缩放保游戏窗口尺寸不变 + 最大化冻结 340ms 干净落位 + 侧栏加宽至 290px 与会话卡片放大防职业截断，非性能轮次，不纳入性能基线对照） | `61493630` + 脏树（`source_dirty: true`，未提交改动；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r17-20261210.exe` | 29,525,504 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `e0a921348d75a117eaba821e6efd2964a069bae35f17d29e0db08c02c83513cb` |
| FEAT-R18（侧栏缩进不改变游戏窗口大小修复 C1–C6 + 会话卡片人物名称完整显示，非性能轮次，不纳入性能基线对照） | `37b357ce85d0151addd016cf12913c91daf91e18` + 脏树（`source_dirty: true`，未提交改动；复用 FEAT-R7 已验运行时，未重编 Rust 运行时） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r18-20261210.exe` | 29,526,016 | `a54c10a1179a9747c69d4696ff864a44e9b061aa7a972cc8a1db955b1ee87e02` | `10c2753b16da389c248fb5f0010e3eeb40cb5ca4c687d073ac5a084e5a0a3296` |
| FEAT-R19（Rust 运行时后台 0 FPS 渲染 + 一次性 GPU 池/延迟队列/1×1 MovieView 排空 + 后台分片 GC + Windows 工作集裁剪 + 2 Hz socket/定时器保活防掉线 + 无黑闪切回；宿主 `WM_APP+0x434` + EcoQoS/优先级协同；侧栏加宽至 340px、会话卡片放大至约 298×104px、关闭键移至右上角并新增 `.closing` 状态与后台 `0帧` 徽章，非性能轮次，不纳入性能基线对照） | `61493630e47295d257bd48eedeb4bff4105aa167` + 脏树（`source_dirty: true`，未提交改动；`-LocalBuild -Clean` 新编译 Rust 运行时，RCDATA 1001–1005 与 7 帧图标校验通过） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r19-20261210.exe` | 29,539,840 | `a4ccdede6f21293af4c4f087d6798cb6e345c5088b3dde7edcb774ec76063172` | `8914de31070cda862ef2433ed0ce3c3003f4b43bd96531f6bc8470c6b5b699a9` |
| FEAT-R20（重启/重载卡片永久灰化死锁修复：`.closing` 与重启严格分离——仅宿主 `removing`（`removeOnExit&&stopping`）或 × 点击后 2500ms 乐观窗口进禁用态，重载期间仅显示「正在重启…」且新进程运行即恢复；宿主 `SendState` 新增 `removing`/`restarting` 字段并在 `StartMovie`/fail 路径清 `restart`/`removeOnExit`，非性能轮次，不纳入性能基线对照） | `61493630e47295d257bd48eedeb4bff4105aa167` + 脏树（`source_dirty: true`，未提交改动；仅 C++ 宿主与 UI 改动，未重编 Rust 运行时，复用 FEAT-R19 运行时，RCDATA 1001–1005 与 7 帧图标校验通过） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r20-20261210.exe` | 29,541,376 | `a4ccdede6f21293af4c4f087d6798cb6e345c5088b3dde7edcb774ec76063172` | `fa7115e69cf7887abf7e8e6497cd017bd3b3e23c1299148168888e374942b40d` |
| FEAT-R21（废除 R19/R20 实机切回卡死的后台 0 帧停循环 + `1×1 MovieView` 收缩 + 阻塞式 `device.poll(Wait)` 路线，改为保持正常 30 FPS 与全尺寸 `MovieView` 的多层非阻塞降运存：仅跳过隐藏窗口 swapchain 上屏、非阻塞 GPU 池收紧（严守 `age>=3` 安全延迟）、后台不可见子树 `BitmapCache` 有界释放与 mask 豁免、温和增量 GC 债务注入、3 秒延迟一次性工作集裁剪；宿主改用 Win32 `ProcessMemoryPriority` LOW/NORMAL（不再 EcoQoS 降频/降 CPU 优先级）并修复新后台窗口首次 `ResizeChild` 回退 `vpRect_`，UI 徽章改为 `省内存`，非性能轮次，不纳入性能基线对照） | `61493630e47295d257bd48eedeb4bff4105aa167` + 脏树（`source_dirty: true`，未提交改动；`-LocalBuild -Clean` 新编 Rust 运行时，RCDATA 1001–1005 与 7 帧图标校验通过，HostTests 229 项全绿） | 2026-12-10 实机（`mh.ps1 logs` / `report -Last 3` 核实：253s, exit=0, panic=0, WS 394.3→163.8 MiB, Private 945.6→1516.7 MiB, GPU 68.8→92.6 MiB (empty=0), slow=11；多开切窗不卡死，另反馈侧栏缩放回归转 R22 根治） | 253 s | `molehero-feat-r21-20261210.exe` | 29,499,392 | `5a6cc7d0fe32463e571ecca493e65fa6395511376ddd32022d146e0b0673b462` | `ba4d0987d312417d4a829d8c7929f9a905b212ab47d3625f53a0b8a57e2edd23` |
| FEAT-R22（彻底根治侧栏收起/展开改变游戏窗口大小：消除 `.side-slot` `padding-left:10px` 导致默认窗收起缩水 10px 并改用 `.side-panel{margin-left:10px}` 消除左跳、新建 `shell_sidebar.h` SSOT 几何头（`ComputeSidebarTransition`/`ComputeRestoreFromZoomTarget`/`RectWithinDeadZone`）、`wasZoomed_` 最大化↔切换↔还原永久同步、RAII 式防 `WM_GETMINMAXINFO` 截断的 `SetWindowPosBypassClamp`、纯移窗不置 `vpForceSync_`、移除最大化 60Hz `panelLoop`，并在 `webview2_navigation_fixture.cpp` 新增 Layer A 全 DPI/窗宽属性测试 + Layer B 真实 WebView2 端到端防回归测试（含 R1-a 还原格与逐边 ≤1px 断言）；新增 `SendState()` 会话级头像门控（`lastSentAvatarBySession_` + `avatarUnchanged`/`resendAvatar`，稳态 IPC 降荷 ~94–98%）与客户端收尾去重（`FinishSidebarAnim(snapToTarget)`）；工作流修复 `report -Last N` 0/1 样本崩溃、打通 `report -Last 3 -Timeline`、交付 `deliver.ps1` 6 输入 `RC_TOUCHED` 增量机制及 `tools/mh/` 去重（`env.ps1` 共用 `Get-MhProp`/`Get-MhVsInstallPath`），非性能轮次，不纳入性能基线对照） | `61493630e47295d257bd48eedeb4bff4105aa167` + 脏树（`source_dirty: true`，未提交改动；免 `-LocalBuild`/`-Clean` 增量交付（`RC_TOUCHED=1`），复用 FEAT-R21 运行时，RCDATA 1001–1005（1003 新 UI）与 7 帧图标校验通过，HostTests 229 项全绿） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r22-20261210.exe` | 29,499,904 | `5a6cc7d0fe32463e571ecca493e65fa6395511376ddd32022d146e0b0673b462` | `ff82e0d55f16093c257d9065e5213e731296de5b8dddad12eb17bcf58869762a` |
| FEAT-R23（多开省运存状态机健壮性加固：跨进程 `WM_APP+0x435` 双向回执（含幂等重发均回执当前生效态）与 Ruffle 启动期无锁原子挂起槽 + `main_window` 就绪补应用、宿主新建 `shell_bgstate.h` 纯状态机（期望/已确认双态、唤醒投递失败/child 失效绝不清已确认态、压制等回执再落 LOW）+ 95 号 250ms 按需对账（12 次上限）与 child 自愈 + 快速切号迟到回执纠偏、`shell_multiclients.h` 全包入口 PID 升级 + `MatchesPid` 双键匹配 + cmd103 真实 PID 解析与脱敏诊断日志、`WM_GETMINMAXINFO` 存量 `LONG` 类型推导修复，非性能轮次，不纳入性能基线对照） | `61493630e47295d257bd48eedeb4bff4105aa167` + 脏树（`source_dirty: true`，未提交改动；`-LocalBuild` 新编 Rust 运行时，RCDATA 1001–1005 与 7 帧图标逐帧校验通过；HostTests 三套件全绿（`shell_multiclients_test` 269 passed / 0 failed）、`ruffle_desktop` 82 passed / 0 failed（`-TouchChanged`）、`MoleHeroDesktop` Release /W4 零错误零警告） | —（未启动实机，待用户验收） | — 未留存（未启动实机） | `molehero-feat-r23-20261210.exe` | 29,522,944 | `79d6334ab5d28b8234a19f003128f82f8f3c91916d2e29a8c4db8af140467cd1` | `088aa1cfba1885eb2b300b01d7d14573e4b040fe376108fe2f59a643d771e3f4` |
| FEAT-R24（拆仓双仓架构落地：定制 Ruffle 引擎迁入同级独立仓 `../new-ruffle`、宿主改用 `RUFFLE_HOST_*` 通用协议注入与任意捕获矩形、共享 Cargo 缓存留守本仓 `build/`，PE 资源全量校验通过，非性能轮次，不纳入性能基线对照） | 运行时配方提交 `074dc4af6065c3eec1d9ddbd91efdb21b3c85fa6`（`../new-ruffle` 干净 `main`）+ 本仓 HEAD `ced24cf2204651927da9e76b8587c4fb7ea9937a` 脏树（`source_dirty: true`，双仓改造 8 文件 + 拆仓清理删除同批提交；复用已验运行时未重编 Rust） | —（未启动实机，待用户验收） | — 未留存 | `molehero-feat-r24-20261210.exe` | 29,525,504 | `d9421af227f83a08d1ed1ad25e9a64c8c203c45218292bedc3d8215ef58d9e90` | `32ea9d47ce8dd8bc759d68e7cd3cbdbacb94e8d5a5a8f07882d64e49910e0d4a` |

R1 基于脏树构建，提交号不代表完整源码，不能作为可复现基线；R2–R6 均为干净提交。R8 基于脏树构建（`source_dirty: true`，交付时 17 个文件，后演进为与 R9/R9.1 累计 25 个文件），提交号仅为基线、未提交改动不在该提交内；R8 已完成 77 s 实机短跑（见 §9），但正式基线仍为 R6，未固化提交前不替代 R6。R9 同样基于脏树构建（`source_dirty: true`，25 个文件未提交），提交号仅为基线；R9 已完成 162 s 实机核查（见 §10，含三项回归），正式基线仍为 R6。R7 为实验链会话（`b2ea3078`，DX12 01:04 / 295 s、Vulkan+HeapStats 15:52 / 327 s），其 EXE 字节与完整 SHA — 未留存，实测摘要见 §11 四代简表。R9.1 同样基于脏树构建（`source_dirty: true`，25 个文件未提交），提交号仅为基线；R9.1 已完成 145 s 实机验收（见 §11），且已修复 R9 三项回归，正式基线仍为 R6。UI-R1 为仅桌面端 UI/窗口改造的交付（990×560 默认视口、浅色系 Win11 Fluent UI、DWM 阴影/圆角；复用 R9.1 已验运行时，未改 Rust 运行时、未做实机性能会话），其实机观感待用户验收，不纳入性能轮次对照，正式基线仍为 R6。FEAT-R1 在此基础上原生对接 Client.swf 登录自动连接的本机 MultiClients 通道（官网/快速逃跑/快速组队/多开与多开同步/设置，宿主多会话托管 ≤6），同样复用已验运行时、不纳入性能对照，待用户实机验收。FEAT-R6 复用 R9.1 已验运行时，新增进图真实装扮头像实时采集（WIC PNG + 磁盘缓存 + 换装自动重采）与右侧零闪烁滑移抽屉（宿主 240ms 缓动与 CSS 锁步、游戏视口恒 990×560），待用户实机验收。FEAT-R7 以 `-LocalBuild` 新编译运行时（SHA `a54c10a1…`），头像改为原版面板离屏条带读回的正面装扮像并透明去底，待用户实机验收。FEAT-R8 复用 FEAT-R7 运行时（SHA `a54c10a1…`），根治侧栏缩进闪烁（动画冻结视口 + 2px 死区 + DPI 物理高度合成）并将头像升级为连通域过滤紧致裁剪版（缓存 `avatars-v2`），待用户实机验收。FEAT-R9 复用 FEAT-R7 运行时（SHA `a54c10a1…`），据实机截图根治头像左侧棕竖线与帽顶绿边、放大头像框并把操作按钮移入三行文档流，待用户实机验收。FEAT-R9b 在 R9 落地后补齐 alpha 快照防污染并以新文件名交付，R9 EXE 原样保留；待用户实机验收。FEAT-R10 据 R9b 实机截图补齐底部领口与帽顶防啃噬、放宽头像裁切并修复卡片图标居中，待用户实机验收。FEAT-R11 头像算法经两张真实原版条×四档 DPI 的真实 C++ 函数递归验证（框绿残留/内孔/文字残笔全零、填充率 100%）后交付，算法仅依赖固定条面几何、线性去色溢与空间分离三项通用事实，待用户实机验收。FEAT-R12 据 FontDLL.swf 全量源码核实根因（右对齐 txt_name 被宽字体左推压人物）后从回传数据层置空 userNick 治本，宿主快照昵称不变；头像侧 x_rel=96 三层防线兜底，待用户实机验收。FEAT-R13 接入原版 %APPDATA%\RecMoleHero\Users.json（空路径安全禁用、原子写、BOM 容忍、pwd 保留合并），首次启动一次性清理 Ruffle 旧登录缓存（clearedRuffleAccounts 持久化，用户存档路径外文件不碰），并以 loginState 门控根治新窗口白板头像覆盖；头像改纯透明无外框。待用户实机验收。FEAT-R14 以规范条序（101/102/断开后紧跟 117 重排、快照 panelSlotIndex=规范下标、头像直用该下标）根治串位；末条 innerB 硬钳 barY+53 防底框压扁；标题栏 toast 区改继承拖动；WASAPI 按子进程 PID 仅当前窗口发声（700ms 轮询，默认开、可关即全解除）。缓存升级 avatars-v7。待用户实机验收。FEAT-R16 新增摩尔勇士 7 帧主题图标接入与交付逐帧 SHA 校验、单实例互斥与子进程 PID 全路径清理、冻结期视口缓存补发、后台首声爆发静音、Users.json 损坏拒覆写、WriteLog 锁外批量刷盘与 pendingLeaderPid 15 秒超时等 P1–P3 修复，UI 升级为现代摩尔勇士 Fluent 风格与微动效/特效；FEAT-R17 改侧栏相对宽缩放使收起/展开不改变游戏窗口尺寸（最大化 340ms 冻结干净落位），侧栏加宽至 290px 并放大会话卡片与头像防止职业信息截断；待用户实机验收。FEAT-R18 完成侧栏缩进不改变游戏窗口大小修复（C1–C6：收起最小宽降至 520 DIP、展开最小轨道宽升至 810 DIP、删除展开目标宽工作区截短、中止侧栏动画补齐目标宽、视口同步 ±2px 死区加固、最大化收起保留 290px 槽位）并修复会话卡片人物名称截断（等级徽章由第一行移至第二行最前）；待用户实机验收。FEAT-R19 运行时新增后台 0 FPS 渲染（宿主经 `WM_APP+0x434` 触发一次性排空 GPU 池/延迟队列并切 1×1 MovieView、后台分片 GC、Windows 工作集裁剪，2 Hz socket/定时器保活防掉线，切回前台无黑闪恢复 30 FPS），宿主 EcoQoS/进程优先级协同；侧栏加宽 340px、会话卡片放大至约 298×104px、关闭键移至右上角并新增 `.closing` 关闭中状态与后台 `0帧` 徽章，`HostTests` 三套与编译、内嵌校验全绿（Rust 侧仅既有 `dynamic_map` dead_code 警告）；待用户实机验收。FEAT-R20 修复 FEAT-R19 实机重载后卡片永久卡在 `.closing` 禁用态（根因为 `updateCard` 以 `stopping` 无条件锁存 `_closing` 且仅在 `stopped` 时清除、重启路径永不产生 `stopped`）；现改为严格分离状态机：仅 `removing` 或 × 点击后 2500ms 乐观窗口进 `.closing`，`restarting` 仅显示「正在重启…」，新进程运行/乐观超时/单窗口即清除且签名含 `isClosing`/`removing`/`restarting`；宿主新增 `removing`/`restarting` 字段并在启动路径清 `restart`/`removeOnExit`，顶部重载按钮仅动画期 `spinning`、无永久禁用；待用户实机复验。产物落在客户端目录，**绝不覆盖已有 EXE**。

## 2. 等长前 71 s 启动窗口对照

为消除会话时长差异，统一截取每次启动后的前 71 s。格式为 **mean / p95 / p99 / max**（ms），`—` 表示该轮未单独拆出该分位。

### render_total

| 轮次 | mean | p95 | p99 | max |
|---|---|---|---|---|
| R1 | 6.532 | 28.0 | 33.8 | 132.4 |
| R2 | 5.029 | 14.7 | 17.2 | 134.3 |
| R3 | 4.238 | 14.3 | 18.7 | 104.9 |
| R4 | 4.295 | 7.3 | 25.2 | 99.2 |
| R5 | 5.100 | 12.0 | 28.9 | 137.6 |
| **R6** | **4.186** | — | 18.348 | — |

### render_record

| 轮次 | mean | p95 | p99 | max |
|---|---|---|---|---|
| R1 | 1.310 | 1.872 | 2.689 | 85.9 |
| R2 | 1.127 | 1.784 | 2.423 | 37.2 |
| R3 | 1.214 | 1.873 | 2.942 | 34.3 |
| R4 | 1.339 | 1.769 | 3.639 | 33.2 |
| R5 | 1.423 | 2.004 | 3.973 | 89.3 |
| **R6** | **1.184** | — | — | — |

### wgpu_submit

| 轮次 | mean | p95 | p99 | max | 备注 |
|---|---|---|---|---|---|
| R1 | 0.004 | 0 | 0 | 3.4 | 尚未修复 `MovieView::submit_timed` 漏计，**不可比** |
| R2 | 0.470 | 1.010 | 1.722 | 3.7 | 首次可计量 |
| R3 | 0.369 | 1.016 | 1.370 | 4.9 | |
| R4 | 0.340 | 0.921 | 1.308 | 5.0 | |
| R5 | 0.399 | 0.874 | 1.191 | 5.9 | |
| **R6** | **0.350** | — | — | — | |

### avm2_frame

| 轮次 | mean | p95 | p99 | max |
|---|---|---|---|---|
| R1 | 3.302 | 4.472 | 6.712 | 35.9 |
| R2 | 3.323 | 4.739 | 6.316 | 36.9 |
| R3 | 2.971 | 4.706 | 10.241 | 33.1 |
| R4 | 3.035 | 4.433 | 9.180 | 210.2 |
| R5 | 3.381 | 5.602 | 11.553 | 268.9 |
| **R6** | **3.417** | **5.353** | — | — |

### gc_step

| 轮次 | mean | p95 | p99 | max |
|---|---|---|---|---|
| R1 | 0.276 | 0.849 | 2.122 | 8.8 |
| R2 | 0.237 | 1.116 | 2.070 | 7.9 |
| R3 | 0.384 | 1.446 | 2.201 | 8.0 |
| R4 | 0.339 | 1.343 | 2.151 | 8.7 |
| R5 | 0.355 | 1.454 | 2.255 | 9.4 |
| **R6** | **0.349** | — | — | — |

### 等长 71 s 慢帧

| 轮次 | 慢帧数 | total 合计 | render 合计 |
|---|---|---|---|
| R1 | 10 | 1764 ms | 596 ms |
| R2 | 7 | 1327 ms | 581 ms |
| R3 | 13 | 2403 ms | 464 ms |
| R4 | 17 | 2864 ms | 666 ms |
| R5 | 16 | 2941 ms | 890 ms |
| R6 | 未单独拆出 | — | — |

## 3. R6 整段会话（391 s，0 panic）

| 指标 | mean | p95 | p99 | max |
|---|---|---|---|---|
| `render_total` | 3.898 | — | 7.467 | 130.8 |
| `render_record` | 1.235 | — | 1.984 | 87.0 |
| `wgpu_submit` | 0.322 | 0.370 | 0.595 | 5.17 |
| `avm2_frame` | 2.735 | 3.074 | 4.904 | 182.4 |
| `gc_step` | 0.387 | 1.684 | 2.367 | 11.23 |

整段慢帧 29 帧、合计 4510.9 ms → 密度 **0.074 帧/s**、**11.5 ms/s**。对照整段慢帧密度：R1 0.106 帧/s、R2 0.205 帧/s / 30.7 ms/s、R3 0.145 帧/s / 22.2 ms/s、R4 0.160 帧/s / 25.5 ms/s、R5 0.225 帧/s / 41.4 ms/s。**R6 的 11.5 ms/s 较 R3 的 22.2 ms/s 降低约 48%。**

## 4. 内存轨迹（首→末采样）

| 轮次 | `proc_private` (MiB) | 斜率 | `proc_ws` (MiB) | `rust_heap` (MiB) | 其它 |
|---|---|---|---|---|---|
| R1 | 2628.6 → 3005.2 | — | 1698.3 → 1818.1 | — | — |
| R2 | 2484.7 → 3140.4（+655.7/60 s） | 4.97 MiB/s | 1614.1 → 1886.4 | 647.0 → 568.3 | 增长最快，属回归 |
| R3 | 2319.3 → 2447.3（+128.0/60 s） | 0.744 MiB/s | 1452.2 → 1515.4 | 580.8 → 679.5 | — |
| R4 | 2679.6 → 2936.4（+256.8/60 s） | 1.96 MiB/s | 1651.8 → 1779.1 | 636.9 → 608.8 | `>=64M` 1024 → 1152 |
| R5 | 单点（66 s）2466.0 | 不可计算 | 1692.1 | 591.8 | `>=64M` 0.0；`1-16M` 1278.2 |
| **R6** | **2396.5 → 2481.9（+85.4/391 s）** | **0.284 MiB/s** | 1463.7 → 1611.9 | 0.0（默认关闭） | `>=64M` 832.0；`1-16M` 247–277 |

R5 只有单点，无法计算斜率；R6 的 0.284 MiB/s 是六个采样点的线性斜率，不能外推为长时间稳态。

## 5. 已实测的正收益

- **透明 `HardLight` 除零修复**：消除颜色矩阵 NaN 产生的异常混合贴图。
- **`currentLabels` 场景名分配省略**：去掉热路径字符串分配，行为不变。
- **分段 CPU 墙钟探针**：慢离屏绘制、慢位图读回、`avm2_frame` / `wgpu_submit` 可分别归因，替代此前"一帧一个总数"的黑盒。
- **`render_record` 与 `wgpu_submit` 收敛**：R6 整段 1.235 ms / 0.322 ms，均低于 R3–R5。
- **慢帧密度**：11.5 ms/s，较 R3 的 22.2 ms/s 降约 48%。
- **私有内存斜率**：0.284 MiB/s，低于 R2 的 4.97、R3 的 0.744、R4 的 1.96。
- **`ByteArray/get length()`** 在 R6 采样中归零（不再进入热点表）。
- **`DllLoader$/doDec()`** 从基线降至 565.6 ms，降幅约 67%。
- **`TrackingAllocator` 门控**：默认关闭，避免原子竞争污染热路径；仅在 `MOLEHERO_HEAP_STATS=1` 时启用。

## 6. 已回退的负优化（教训）

| 尝试 | 轮次 | 现象 | 处置 |
|---|---|---|---|
| 激进资源冷却 600 / 180 帧 | R4 | 冷资源被过度逐出后反复重建，`proc_private` 斜率升至 1.96 MiB/s，慢帧 total 升到 2864 ms | R5/R6 回退到保守老化窗口 |
| `DynamicMap` 改 `Box` + `reserve_exact(1)` | R4/R5 | 分配与扩容模式变差，缓存局部性下降 | R6 回退为紧凑布局 |
| WGPU `MemoryHints::Manual` 4..8 MiB 默认 + 30 帧老化 | R5 | `render_total` 均值反升到 5.100 ms（p95 12.0、max 137.6），慢帧 2941 ms | R6 把 Manual 改为 **opt-in**（`MOLEHERO_WGPU_BLOCK_MIB`），默认回到驱动调优的 `MemoryUsage` |
| 未门控的 `TrackingAllocator` 原子计数 | R5 | 每次分配都走原子操作，热路径被污染 | R6 改为默认关闭，仅调试时开启 |
| `BitmapCache` 600 帧冷却 + `loaded_bitmaps` 无休眠轮转 | R9 | `evict_scans 150624→281952`、`evict_rej_shared 68170→177637`、`evicted_bitmaps 0→4`，600 帧窗口过激且空转 | R9.1 保守化：3600/1800 帧、扫描上限 8/16、Bitmap 通道独立游标 + 60 帧休眠；扫描降至 `2239→4061`（−98.6%） |
| 路线 B：换 `mimalloc` / 压 `<1M` 活堆 | R7 Vulkan HeapStats 核算 | `rust_heap 569.1→689.7 MiB`（`peak 643.4→736.7 MiB`，末点 live = 93.6% peak，回落差中位 ~70 MiB）；堆桶 `32K=153.7M / 256B=102.3M / >256K=89.8M` | 活堆占比过高，期望收益被实测否定，不作主路线；`32K` 桶仅保留可选定向采样 |
| 继续微调资产冷淘汰 | R9.1 后 | 三项回归已修复，但第二分钟重场景 `Private 1454.4 / WS 982.6 / GPU 194.7 MiB`（`16-64M 271.7→555.8M`、`<1M 469.5→622.9M`），慢帧改由三类旧瓶颈主导 | 冷淘汰边际收益见底，下一阶段转路线 A（见 §7） |

结论：**分配策略与显存提示的"更省内存"直觉不等于更快**；在缺少同场景 A/B 时，优先保留驱动默认值，把激进策略做成可回滚的开关。

## 7. 下一阶段瓶颈路线图

| # | 瓶颈 | 规模 | 方向 |
|---|---|---|---|
| 1 | 单帧 ~43,400 KiB 纹理上传 | R9.1 重复单帧大上传，慢帧 `16 / 16.86 ms/s` 的首要嫌疑 | 路线 A：查 `render/wgpu/src/` 上传去重路径，确认是否同纹理重复上传；同场景 A/B 验证 |
| 2 | `sock` 同步阻塞 | R9.1 慢帧归因 `sock 785.9 ms`，单帧尖峰 98–173 ms | 路线 A：`core/src/socket.rs` 预算（`MOLEHERO_SOCKET_BUDGET_MS` / `MOLEHERO_SOCKET_MAX_ACTIONS`）下先量化单帧动作数与解码成本 |
| 3 | `render_record` 纯 CPU 尖峰 + present 残差 | R9.1 慢帧归因 `render_record 580.7 ms`，尖峰 112–119 ms，present 残差 6–11 ms | 路线 A：记录路径（`render/wgpu/src/lib.rs`、`backend.rs`）与帧维护纯 CPU 部分；残差单列，不得混算 |
| 4 | `avm2` 帧维护 | R9.1 慢帧归因 `avm2 695.3 ms`，与 `sock`、`render_record` 并列前三 | 次级：`core/src/player.rs` 帧维护与 AVM2 热点（按 [帧诊断工作流](workflows/frame-diagnostics.md) 分阶段口径），路线 A 三尖峰收口后再排 |
| 5 | 固化提交与 `32K` 桶采样（可选） | 当前 25 个未提交文件；R7 第一大堆桶 `32K=153.7M` | 经授权先固化 R8–R9.1 里程碑；`32K` 仅 `MOLEHERO_HEAP_STATS=1` 定向采样，不据此换分配器（见 §6 路线 B） |

上述均为**候选**，未经同场景 A/B 不得声称已解决。

## 8. 登记规则

1. 每轮交付后在「1. 轮次与产物」补一行，缺失字段填 `— 未留存`，**不得倒推或估算**。
2. 指标只登记已按 [帧诊断工作流](workflows/frame-diagnostics.md) 明确窗口与 `player_id` 的汇总值。
3. 回退的改动必须写进「6. 已回退的负优化」，避免下一轮重复踩坑。
4. 会话时长、路线、窗口或后台负载不一致时，只能作方向性比较，不能写"提升 N%"。

## 9. R8 改动摘要（未提交、已实测 77 s）

R8 交付 EXE `molehero-opt-r8-20261209.exe`（29,070,336 字节，EXE SHA-256 `4afce1a2f2a2b69f52775702eab9c110f1992cda30938ef0b280dbdfe1ea1d41`，运行时 SHA-256 `b2545cb69fb73d94fb69e14d18909413abbf670f6aacd5bd409bb3ed0528bc98`，见「1. 轮次与产物」）；基线提交 `f923a1f3847138b592d8aa62aad3dd4490d07c48`，工作区为未提交脏树（`source_dirty: true`，共 17 个改动文件），已完成 77 s 实机短跑（见本节实测摘要），正式性能基线仍为 R6，不得以短跑替代基线。交付前以 `-RunTests` 运行宿主测试（`shell_paths_test` 全项 PASS、`webview2_navigation_fixture` PASS）；此前 `tools/mh.ps1 test -Changed` 结果为宿主 C++、ruffle_core 204/204、ruffle_render_wgpu 58/58、ruffle_desktop 75/75，0 failed。

- **图形后端选择**：Vulkan 优先，全链路回退 DX12/GL；修复 `--graphics auto` 的解析与透传（`launcher/client/shell_paths.h` 及渲染后端）。
- **`GraphicShared` 懒解析**：冷路径丢弃已解析态 AST；`RETESSELLATION_CACHE_SIZE` 由 4 降为 2。
- **自适应 GC**：偿债步长自适应；冷位图扫描跳过未解码条目；去除每秒 `VirtualQuery` 调用。
- **Vulkan 专属空闲纹理池**：30 帧 / 16 MiB 上限；补全 `GpuLiveBreakdown` / `PrivateVmBreakdown` 诊断与 `MOLEHERO_GPU_REPORT=1` 报告入口。

**R8 实测摘要（2026-12-09 18:25:49–18:27:06 +08:00，77 s，单点采样 @63 s，运行时 `b2545cb6…`）**：默认 `--graphics auto` 零环境变量直达 Vulkan 独显；`Private 1510.5 MiB`、`WS 887.1 MiB`、`<1M 548.9 MiB`、`16-64M 698.9 MiB`、`>=64M 0.0`、`GPU 220.2 MiB`（`empty=329/84.5M`）、`shape_cpu 14.0 MiB`（−80%）、`gc_debt=0`；`render_total 4.233/8.318/27.183/190.942 ms`，慢帧 `20 / 42.35 ms/s`。

## 10. R9 改动摘要（未提交、已实测 162 s）

R9 交付 EXE `molehero-opt-r9-20261209.exe`（29,078,016 字节，EXE SHA-256 `798038645ec1847e8909fda8516d8ec796037bf9b08f69a3445b498e7879097c`，运行时 SHA-256 `2d7f515a9af449be4d4a17c42778fb6103160245fe4906a115d2ddde22aad155`，见「1. 轮次与产物」）；基线提交 `f923a1f3847138b592d8aa62aad3dd4490d07c48`，工作区为未提交脏树（`source_dirty: true`，共 25 个改动文件），已完成 162 s 实机核查（见本节实测摘要，含三项回归），正式性能基线仍为 R6。交付前以 `-RunTests` 运行宿主测试（`shell_paths_test` 全项 PASS、`webview2_navigation_fixture` PASS）；此前 `tools/mh.ps1 test -Changed` 结果为宿主 C++、ruffle_core 211/211、ruffle_render_wgpu 58/58、ruffle_desktop 75/75，0 failed。

- **BitmapCache 帧间冷释放**：零 `unsafe`，挂在 `GcRootData` + `RenderContext` 弱引用登记，1800/600 帧冷却释放纹理并标记脏态，下次绘制无损重建；`GpuLiveLine` 拆分 `empty_pool` 诊断计数。
- **MorphShapeShared.frames 有界 LRU**：上限 8，连同 CPU Shape 与 GPU `shape_handle` 一并淘汰。
- **修复 BitmapData 冷 CPU 像素淘汰两漏洞**：`overwrite_cpu_pixels_from_gpu` 的 `u64::MAX` 改为真实帧号；`sync`/`read_area`/`pixels`/`pixels_rgba`/`set_cpu_dirty` 接入 `touch_cpu_pixels`。
- **冷位图扫描索引化**：`MovieLibrary.loaded_bitmaps` 仅收已解码位图，`cold_resources` 仅收 Graphic，消除 89% `Unloaded` 空扫与双通道互抢。
- **顺手堆削减**：`VerifiedMethodInfo` `shrink_to_fit`、`MovieClipData.queued_tags` 释放空桶、`DictionaryObject` 弱键死条目直接物理删除。

**R9 实测摘要（2026-12-09 18:57:56–19:00:38 +08:00，162 s，2 点采样 @64 s/124 s，运行时 `2d7f515a…`）**：`Private 1376.6→1435.3 MiB`、`WS 893.9→950.2 MiB`、`GPU 134.2→124.0 MiB`（`empty 46→59 / 17.4→29.1M`，较 R8 的 220.2 MiB −44%）、`evicted_caches 473→594`；`render_total` 全窗 `4.427/10.242/16.417/111.739 ms`（71 s 对齐 `3.789/5.307`），慢帧 `9 / 8.74 ms/s`。同时暴露三项回归：`evict_scans 150624→281952`、`evict_rej_shared 68170→177637`、`evicted_bitmaps 0→4`，且 `BitmapCache` 600 帧窗口过激——为下方 R9.1 三项纠偏的动因（见 §6）。

## 11. R9.1 改动摘要（未提交、已实测 145 s）

R9.1 交付 EXE `molehero-opt-r9.1-20261209.exe`（29,097,984 字节，EXE SHA-256 `4db585eaa27d33b8cdfce55b3f84790eac1f3e41947d9e29828685f09cb8b59c`，运行时 SHA-256 `fdae6bcf7b326462e6594165b1c14ae3cc8a7292150f00fea7cb3f811b9fc48e`，见「1. 轮次与产物」）；基线提交 `f923a1f3847138b592d8aa62aad3dd4490d07c48`，工作区为未提交脏树（`source_dirty: true`，共 25 个改动文件），已完成 145 s 实机验收（见本节实测摘要，已修复 R9 三项回归），正式性能基线仍为 R6。交付前以 `-RunTests` 运行宿主测试（`shell_paths_test` 全项 PASS、`webview2_navigation_fixture` PASS）；此前 `tools/mh.ps1 test -Changed` 结果为宿主 C++、ruffle_core 213/213、ruffle_render_wgpu 58/58 + 2 ignored、ruffle_desktop 75/75，0 failed。

- **BitmapCache 冷却保守化**：独立 `cold_bitmap_cache_frames` 计数，常态 3600 帧（≈120 s）/ 压力 1800 帧（≈60 s），废弃 600 帧窗口；每帧扫描上限收紧至 8/16；命中淘汰时置 `tracked = false` 并移出登记表，待下次重建有效纹理再重新入队。
- **`loaded_bitmaps` 扫描空转消除与 `Graphic → Bitmap` 解锁链恢复**：`Library::evict_cold_resources_step` 中 Graphic 通道每步独立先行用满 `max_items`，Bitmap 通道独立游标 + `max_items.min(16)` 限额 + 绕完完整一圈后休眠 `BITMAP_EVICT_PASS_COOLDOWN_FRAMES = 60` 帧。
- **`MorphShapeShared.frames` 有界 LRU 上限放宽**：由 8 防御性放宽至 32。
- **离线验证摘要**：`tools/mh.ps1 test -Changed`（宿主 C++、ruffle_core 213/213、ruffle_render_wgpu 58/58 + 2 ignored、ruffle_desktop 75/75，0 failed）与交付 `-RunTests` 均通过。
### R9.1 实机验收摘要（145 s）

- **成功修掉 R9 三项回归**：`evict_scans 2239→4061`（−98.6%）、`evict_rej_shared 827→1843`、`evicted_shapes/bitmaps 1071/84` 恢复正常；全窗 `render_total 3.717/9.110/13.012/124.053 ms`（0 窗触碰 16.6 ms）。修复手段见上：`BitmapCache` 3600/1800 帧冷却、扫描上限 8/16 与移出登记表，`loaded_bitmaps` 独立游标 + `max_items.min(16)` 限额 + 60 帧休眠，`MorphShapeShared.frames` LRU 上限放宽至 32。
- **首分钟创四代最低**：`Private 930.0 MiB`、`WS 701.4 MiB`、`GPU 94.4 MiB`。
- **第二分钟进重场景后回升**：`Private 1454.4 MiB`、`WS 982.6 MiB`、`GPU 194.7 MiB`（`16-64M 271.7→555.8M`、`<1M 469.5→622.9M`）。
- **慢帧由三类未治旧瓶颈主导**：`16 / 16.86 ms/s`，归因 `sock 785.9 ms` + 重复单帧 `~43,400 KiB` 纹理上传、`avm2 695.3 ms`、`render_record 580.7 ms` + present 残差 6–11 ms。下一阶段按 §7 路线 A 排查，不再微调冷淘汰（见 §6）。

### R7→R9.1 四代简表

| 代次 | 会话 | Private / WS（MiB） | GPU 与关键堆（MiB） | `render_total` mean/p95/p99/max（ms） | 慢帧 |
|---|---|---|---|---|---|
| R7 DX12 | `b2ea3078` 01:04，295 s（日期 — 未留存） | Private `2492.2→3229.3` / WS `1499.7→1785.3` | `>=64M 896→1472` | `3.992/4.753/15.703/189.351` | `33 / 18.73 ms/s` |
| R7 Vulkan+HeapStats | `b2ea3078` 15:52，327 s（日期 — 未留存） | Private `1294.4→1770.5` / WS `952.7→1173.9` | GPU `125.5→178.6`；`<1M 619.8→820.4`；`16-64M 405.5→687.3`；`shape_cpu 65.6→74.9`；`rust_heap 569.1→689.7`（peak `643.4→736.7`，末点 live = 93.6% peak，回落差中位 ~70 MiB；堆桶 `32K=153.7M / 256B=102.3M / >256K=89.8M`） | `3.835/9.024/11.498/120.425` | `23 / 10.56 ms/s` |
| R8 | 2026-12-09 18:25:49–18:27:06 +08:00，77 s（单点采样 @63 s） | Private `1510.5` / WS `887.1` | GPU `220.2`（`empty=329/84.5M`）；`<1M 548.9`；`16-64M 698.9`；`>=64M 0.0`；`shape_cpu 14.0`（−80%）；`gc_debt=0` | `4.233/8.318/27.183/190.942` | `20 / 42.35 ms/s` |
| R9 | 2026-12-09 18:57:56–19:00:38 +08:00，162 s（2 点采样 @64 s/124 s） | Private `1376.6→1435.3` / WS `893.9→950.2` | GPU `134.2→124.0`（`empty 46→59 / 17.4→29.1M`，较 R8 −44%）；`evicted_caches 473→594` | 全窗 `4.427/10.242/16.417/111.739`（71 s 对齐 `3.789/5.307`） | `9 / 8.74 ms/s` |
| R9.1 | 2026-12-09 19:45:01–19:47:26 +08:00，145 s（2 点采样 @63 s/124 s） | 首分钟 Private `930.0` / WS `701.4`；第二分钟 `1454.4 / 982.6` | GPU 首分钟 `94.4`，第二分钟 `194.7`；`evict_scans 2239→4061`（−98.6%）、`evict_rej_shared 827→1843`、`evicted_shapes/bitmaps 1071/84` | `3.717/9.110/13.012/124.053`（0 窗触碰 16.6 ms） | `16 / 16.86 ms/s` |

注：R7 的 EXE 字节与完整 SHA — 未留存（仅留存 `b2ea3078` 与上表时段/时长）；R8–R9.1 的字节、EXE SHA 与运行时 SHA 见 §1 表。正式性能基线仍为 R6（`08e828b9`）。
