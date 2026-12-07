# 开发与 GitHub 协同指南

本指南覆盖从**直读上游源码、编写 Ruffle 补丁、托管编译、取包安装到本机 MSVC 封装与离线验证**的完整操作路径。

---

## 1. Git Sparse-Checkout 与 GitHub 插件用法

仓库根目录 `.git` 连接到 `https://github.com/lllcc666/ruffle.git`（`molehero` 分支），通过 `--no-cone` sparse-checkout 仅检出 MoleHero 相关工作目录，避免在本地检出数万个未改动的上游 Rust 文件。

### 常用本地 Git 检查

```powershell
git status --short
git sparse-checkout list
git fetch origin molehero --depth=1
```

### 直接用 GitHub 插件操作远端（免克隆、免 curl）

| 目的 | 工具调用示例 |
|---|---|
| 读固定上游 `v0.8.0` 源码 | `github_repo({ action: "read_file", repo: "ruffle-rs/ruffle", ref: "cd4cb8f45f144d5a9209f496ee09b60ad136b5b3", path: "render/wgpu/src/backend.rs" })` |
| 读 `molehero` 分支远端文件/目录 | `github_repo({ action: "read_file", ref: "molehero", path: "tools/build-ruffle-native.ps1" })`（省略 `repo` 自动识别当前仓库） |
| 查 Actions 列表 / 失败日志 / 触发 | `github_run({ action: "list", limit: 10 })` / `github_run({ action: "log_failed", run_id: "..." })` |
| 查分支对比或工件下载 URL | `github_api({ endpoint: "repos/lllcc666/ruffle/actions/runs/<RUN_ID>/artifacts" })` |
| 自动汇总 CI 失败诊断 | `github_task({ action: "diagnose_ci", run_id: <RUN_ID> })` |

---

## 2. 暖源码树与补丁工作流

```powershell
# 1. 同步六份补丁；同步前先保存树内未导出的改动
pwsh -NoProfile -File ./tools/sync-ruffle-worktree.ps1

# 2. 在 build/ruffle-src/ 批量编辑，用固定缓存运行一次合并测试，再导出
$repo = (Get-Location).Path
$env:RUSTUP_HOME = Join-Path $env:TEMP 'ruffle-pool-UJ6wZSZ6\rustup'
$env:CARGO_HOME = Join-Path $repo 'build/ruffle-cargo-home'
$env:CARGO_TARGET_DIR = Join-Path $repo 'build/ruffle-final-fresh-check'
$env:PATH = "D:\Rust\.cargo\bin;$env:PATH"
$tc = ((& rustup.exe toolchain list | Select-Object -First 1) -replace '\s.*$', '').Trim()
Push-Location build/ruffle-src
try { & rustup.exe run $tc cargo test --offline --locked -p ruffle_core -p ruffle_render_wgpu; if ($LASTEXITCODE) { throw 'cargo test failed' } }
finally { Pop-Location }
pwsh -NoProfile -File ./tools/export-patches.ps1

# 3. 提交并推送后，等待 Actions 完成，安装并交付
git add docs/ruffle-*.patch
git commit -m 'Update Ruffle patches'
git push origin molehero
pwsh -NoProfile -File ./tools/install-actions-build.ps1 -RunId 'Actions运行ID'
pwsh -NoProfile -File ./tools/deliver-desktop.ps1 -DeliverName '独立交付文件名.exe'
```

`build/ruffle-src/` 是唯一持久源码树，初次从 `build/ruffle-upstream-cd4cb8f4.tar.gz` 初始化，后续原地恢复基线并按配方顺序应用补丁；不再每轮删除重解压。同步会丢弃树内未导出改动；`-ApplyUpTo N` 仅应用前 N 份，`-CleanSwitch` 恢复纯净基线。仅文件内容不变时保留时间戳，首次使用新源码路径仍可能触发编译。

导出器按子系统路由并拒绝未分类文件或重叠，固定 #01 的 SHA-256；`-CheckOnly` 可预演，`& ./tools/export-patches.ps1 -Patches 3,4,6` 只导出指定项。新增、重命名或调整补丁顺序时，必须同步修改 [构建脚本](../tools/build-ruffle-native.ps1) 的配方和 [Actions 工作流](../.github/workflows/build-ruffle-native.yml) 的 sparse-checkout 列表。独立预演可用 `pwsh -File tools/validate-ruffle-patches.ps1`；GPU 夹具见 [HARDLIGHT.md](../tools/audit/HARDLIGHT.md)。

全轮最多一次合并 `cargo test`，只在修复失败后重跑失败项。保持共享 Cargo 缓存和目标目录，禁止创建平行检查目录。

---

## 3. 安装 Actions 运行时

```powershell
pwsh -NoProfile -File ./tools/install-actions-build.ps1 -RunId 'Actions运行ID'
# 已下载工件也可指定 -Commit '40位配方提交SHA' -ArtifactPath '工件路径'
```

安装前校验 6/6 补丁来源哈希、配方提交、上游基线、PE 架构和可执行文件哈希。成功后默认清理旧 `runtime/native/*` 目录；需要保留旧运行时可加 `-KeepOld`。下载的临时 ZIP 自动清理。

---

## 4. 本机编译与交付桌面单 EXE

需要 MSVC 2022（x64）、Windows SDK、CMake ≥ 3.24 和 `tools/dependencies/webview2-1.0.3595.46/`。脚本原地复用 `build/desktop-de2bf33f`，通过 CMake 校验运行时、来源记录与宿主补丁，再核对 5 项内嵌 PE 资源。

```powershell
pwsh -NoProfile -File ./tools/deliver-desktop.ps1 -Commit '<40位配方提交SHA>' -DeliverName '<独立文件名>'
```

已安装且唯一的运行时可省略 `-Commit`；也可用 `-RunId` 下载并安装，或用 `-RuntimeDir` 指定某个 40 位提交目录。默认跳过游戏输入基线和离线夹具：需要核对 12 项原版输入时显式加 `-VerifyGameInputs`；修改 `launcher/client/ui/`、`shell_navigation.h` 或 `shell_paths.h` 时，在交付前加 `-RunTests` 运行 [两个离线夹具](../launcher/client/tests/README.md)。旧参数 `-SkipTests` 仍可用，不能与 `-RunTests` 同时使用。

脚本把已计算的运行时哈希传给 [PE 资源校验脚本](../tools/verify-embedded-resources.ps1) 的 `-RuntimeSha256`，避免再次读取运行时；单独调用时省略该参数会自行计算。CMake 仍独立校验运行时和来源记录。默认增量构建；需要干净构建时加 `-Clean`。

游戏目录 `D:\new-molehero\Client\` 的原文件只读；脚本以独立文件名复制 EXE，禁止覆盖，保留最新工作区工件并清理旧桌面构建目录。**EXE 落地即完工**：不在交付后重算未改动的 12 项基线、重跑未改动的夹具、反复润色文档，或为更新进度再次 commit / push；常规交付不逐版更新 [运行时兼容跟踪](runtime-compatibility.md)，架构或基线配方变更时在交付前一次同步提交。

验证结束后清理 `build/ruffle-patch-check`、`build/fixture-*`、`$env:TEMP\molehero-webview2-fixture-*` 和一次性探针、临时脚本、ZIP 与日志。不得启动游戏、Ruffle 或连接游戏服务器代替用户验证。
