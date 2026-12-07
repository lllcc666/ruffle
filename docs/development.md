# 开发与工作流

本机为 Windows + PowerShell 7、VS 2022 C++ x64、JDK、Rust 和 WebView2 SDK。Ruffle 源码直接位于仓库根目录；稀疏检出排除上游测试资源 `tests/tests/swfs/`。边界和缓存见 [AGENTS.md](../AGENTS.md)。

## 统一入口

```powershell
pwsh -NoProfile -File tools/mh.ps1 logs [-Session 1] [-AllSessions] [-Json]
pwsh -NoProfile -File tools/mh.ps1 env [-Refresh]
pwsh -NoProfile -File tools/mh.ps1 doctor
pwsh -NoProfile -File tools/mh.ps1 test -Scripts
pwsh -NoProfile -File tools/mh.ps1 test -Core -Audio -Wgpu -Dx12 -Host
pwsh -NoProfile -File tools/mh.ps1 build [-KeepOld] [-Force] [-RefreshEnv] [-CheckReuse]
pwsh -NoProfile -File tools/mh.ps1 deliver -LocalBuild -DeliverName '<独立文件名>.exe'
pwsh -NoProfile -File tools/mh.ps1 install -RunId '<Actions运行ID>'
```

`logs` 按 host 记录的北京时间会话边界过滤 UTC 日志，输出 SHA、退出码、全部内存样本、慢帧 Top 10、错误模板和可定时的 panic；默认最近会话，`-Session 4` 为倒数第四个。重叠会话、缺少结束记录及无时间戳 panic 不可可靠归属；只有一个内存样本时增量为空。URL 的 `mm=` 被脱敏，分享前仍须核对其他敏感信息。

`test` 可组合 `-Core`、`-Audio`、`-Wgpu`、`-Dx12`、`-Host`、`-Scripts`、`-All`；Core 覆盖音频时不重复运行该子集，Dx12 选择标为 ignored 的 `gpu_` 测试。前四组调用离线 Cargo 测试；宿主夹具可能编译测试程序；脚本组运行三个 PowerShell 测试脚本。根据任务授权选择，未改 Rust 时无需运行 Cargo；各 Cargo 和宿主分组在本次脚本改造中未运行。

`env` 将 VS x64 环境、JDK 与固定 Rust/Cargo 路径注入当前进程；调用子进程不会改变父 PowerShell 环境，需要当前会话使用时先 `Import-Module ./tools/mh.psm1; Import-MhDevEnv`。缓存保存到 `build/.env-cache.json`，校验 vcvars64、java、rustup 的路径及时间戳；`-Refresh` 强制重建。删除缓存可强制冷加载；捕获临时 CMD 在正常完成或失败时清理。

本次离线实测：日志单会话 349.39 ms、26 会话 162.50 ms（后者为同进程第二次调用）。PE 资源校验首次 169.51 ms、重复 62.87 ms；对照输入来自 EXE 内的测试夹具，未与原始输入文件比对。为检测 VS 实例切换，环境缓存命中仍需查询 vswhere。

`build` 可复用已有直接本机构建：工作树无未提交项、提交、Rust 版本、MSVC/JDK 等工具路径、大小与时间戳及构建环境变量指纹相同，来源声明为干净且实际运行时 SHA 匹配。任一条件不满足则构建；`-Force` 禁用跳过，`-CheckReuse` 只报告判定且不编译。旧来源没有构建环境指纹时不复用；该指纹覆盖记录的工具和变量，不能证明全部依赖或工具链文件未发生变化。

`deliver` 对显式目标先拒绝覆盖；CMake 缓存的运行时路径、SHA、SDK、源目录和生成器均匹配且未指定 `-Clean` 时跳过显式 configure。仍执行构建与 5 项 PE 资源核验；最终复制使用不覆盖语义。默认清理旧运行时，`-KeepOldRuntimes` 保留。未授权交付时不要执行此命令。

## 原入口与参数

| 原脚本 | 参数（省略时沿用脚本默认值） |
|---|---|
| `build-local-runtime.ps1` | `-KeepOld -Force -RefreshEnv -CheckReuse`；默认均为 false。 |
| `build-ruffle-native.ps1` | 无参数；限授权 GitHub-hosted Windows x64 工作流 |
| `deliver-desktop.ps1` | `-RunId -Commit -DeliverName -RuntimeDir` 默认为空；`-ClientDir` 默认为 `D:\new-molehero\Client`；`-LocalBuild -RunTests -SkipTests -VerifyGameInputs -Clean -KeepOldRuntimes` 默认均为 false。 |
| `install-actions-build.ps1` | `-Kind Native`；`-Commit -ArtifactPath -RunId` 默认为空；`-Repo lllcc666/ruffle`；`-ArtifactName molehero-ruffle-native-v0.8.0-win64-compile-only`；`-Chunks 12`（1–32）；`-KeepOld` 默认为 false。 |
| `verify-embedded-resources.ps1` | `-Exe -RuntimeExe -RuntimeLicense -UiHtml -WebLicense -WebNotice` 必填；`-RuntimeSha256` 可选、须为 64 位十六进制。 |

`mh.ps1 build/deliver/install/verify` 转发对应参数；verify 除可选 SHA 外均需路径。安装器支持 `-Commit <40位SHA> -ArtifactPath <目录或ZIP>`，校验仓库、提交、目标、PE 和来源哈希；`-RunId` 使用 gh 凭据下载。旧版已安装运行时的 `native-build-provenance.txt` 仍由 CMake 接受，JSON 来源优先。

## 备用构建与排障

[Actions 工作流](../.github/workflows/build-ruffle-native.yml) 以锁定依赖直接构建 Windows x64，上传可校验来源；无需复制源码。环境缓存不可用时先执行 `env -Refresh`，再核对 VS 2022、JDK 与固定 Rust 路径。配置不一致时使用 `deliver -Clean`；现有交付文件必须另取名称。日志和离线证据不足以证明游戏性能或稳定性。
