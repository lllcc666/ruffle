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

## 2. 修改或新增 Ruffle 运行时补丁（闭环清单）

1. **查冲突矩阵**：先查 [运行时兼容跟踪](runtime-compatibility.md#2-补丁顺序与上游文件冲突矩阵)，确认目标上游文件是否被前序补丁修改。
2. **生成 LF 补丁**：基于 `v0.8.0`（及所有前序补丁叠加后的上下文）编写 `docs/ruffle-<topic>.patch`，确保使用 LF 换行（本地已设置 `core.autocrlf=false`）。
3. **双处同步配方**（新增、改名或调整顺序时必改两处）：
   - [tools/build-ruffle-native.ps1](../tools/build-ruffle-native.ps1) 中的 `$requiredPatches` 数组；
   - [.github/workflows/build-ruffle-native.yml](../.github/workflows/build-ruffle-native.yml) 中的 `sparse-checkout` 列表。
4. **推送前本地累积预演**：复用工作区的 [上游归档](../build/ruffle-upstream-cd4cb8f4.tar.gz)，按构建配方的顺序逐个检查并应用补丁：

   ```powershell
   pwsh -NoProfile -File ./tools/validate-ruffle-patches.ps1
   ```

   [预演脚本](../tools/validate-ruffle-patches.ps1) 使用固定目录 `build/ruffle-patch-check`，结束时自动清理。需要继续运行 GPU 像素夹具时可加 `-KeepSource`；测试结束后必须清理 `build/ruffle-patch-check`。

   **协作与编译预算**：遵循 [多代理高效协作与编译预算铁律](../AGENTS.md#5-多代理高效协作与编译预算铁律)。多补丁或跨目录修改先并行只改源码，再由专职构建代理执行 1 次合并编译测试、1 次导出和 1 次校验；全轮最多 1 次合并 `cargo test`，仅修复编译或断言报错后复跑报错项，基线哈希只在补丁导出后核算一次。

   并行写入任务被接管前，先停止并确认原任务已结束。

   **本地快速 `cargo check` / 单元测试（固定缓存原地复用）**：

   ```powershell
   # 一键应用全部补丁 -> 在固定缓存跑 cargo check --offline --locked -> 自动清理源码目录
   pwsh -NoProfile -File ./tools/check-ruffle-local.ps1

   # 如需跑特定 crate 的单元测试：
   pwsh -NoProfile -File ./tools/check-ruffle-local.ps1 -Packages ruffle_core -Test -TestFilter <filter>
   ```

   该脚本固定复用以下三处环境（**严禁**新建平行 `build/ruffle-*-check`、`*-baseline` 或 `ruffle-patch-check-*`）：
   - `RUSTUP_HOME = $env:TEMP\ruffle-pool-UJ6wZSZ6\rustup`（配合 `D:\Rust\.cargo\bin`）
   - `CARGO_HOME = build/ruffle-cargo-home`（共享离线 crates.io / git 缓存）
   - `CARGO_TARGET_DIR = build/ruffle-final-fresh-check`（唯一共享编译靶目录，与 [HARDLIGHT.md](../tools/audit/HARDLIGHT.md) 一致）

   如需在本地跑 HardLight WGSL / 像素夹具，按 [HARDLIGHT.md](../tools/audit/HARDLIGHT.md) 执行并在结束后立即删除 `build/ruffle-patch-check`。

5. **推送或手动触发托管编译**：提交并推送到 `origin/molehero`（命中 `.github/workflows/build-ruffle-native.yml`、`tools/build-ruffle-native.ps1` 或 `docs/ruffle-*.patch` 自动触发），或在仓库 Actions 恢复启用后直接调用 `github_run({ action: "trigger", workflow: "build-ruffle-native.yml", ref: "molehero" })` 手动触发 `Build MoleHero native Ruffle (compile only)`。

---

## 3. 下载并校验安装 Actions 运行时工件

CI 成功后，工件 `molehero-ruffle-native-v0.8.0-win64-compile-only` 保留 7 天（含原生 EXE 与 `native-build-provenance.txt`）。

```powershell
# 1) 用 github_api 查出 archive_download_url 后，IPv4 断点续传下载到临时目录（勿并发下载同一 URL）
$token = ("protocol=https`nhost=github.com`n`n" | git credential fill | Select-String '^password=').ToString().Split('=',2)[1]
curl.exe -L --ipv4 --retry 3 --retry-delay 5 -C - -H "Authorization: Bearer $token" "<ARCHIVE_URL>" -o "$env:TEMP\ruffle-native.zip"

# 2) 校验配方提交 SHA、上游基线、PE 架构与 SHA-256，并安装至 runtime/native/<commit>/
pwsh -NoProfile -File ./tools/install-actions-build.ps1 `
  -Kind Native `
  -Commit <40位配方提交SHA> `
  -ArtifactPath "$env:TEMP\ruffle-native.zip"

# 3) 清理临时下载包
Remove-Item -LiteralPath "$env:TEMP\ruffle-native.zip"
```

---

## 4. 本机编译与交付桌面单 EXE

需要 MSVC 2022（x64）、Windows SDK、CMake ≥ 3.24 和 `tools/dependencies/webview2-1.0.3595.46/`。脚本原地复用 `build/desktop-de2bf33f`，通过 CMake 校验运行时、来源记录与宿主补丁，再核对 5 项内嵌 PE 资源。

```powershell
pwsh -NoProfile -File ./tools/deliver-desktop.ps1 -Commit '<40位配方提交SHA>' -DeliverName '<独立文件名>'
```

已安装且唯一的运行时可省略 `-Commit`；也可用 `-RunId` 下载并安装 Actions 工件。默认跳过游戏输入基线和离线夹具：需要核对 12 项原版输入时显式加 `-VerifyGameInputs`；修改 `launcher/client/ui/`、`shell_navigation.h` 或 `shell_paths.h` 时，在交付前加 `-RunTests` 运行 [两个离线夹具](../launcher/client/tests/README.md)。旧参数 `-SkipTests` 仍可用，不能与 `-RunTests` 同时使用。

脚本把已计算的运行时哈希传给 [PE 资源校验脚本](../tools/verify-embedded-resources.ps1) 的 `-RuntimeSha256`，避免再次读取运行时；单独调用时省略该参数会自行计算。CMake 仍独立校验运行时和来源记录。交付时执行一次干净构建，避免编辑工具保留源码时间戳时误用旧对象。

游戏目录 `D:\new-molehero\Client\` 的原文件只读；脚本以独立文件名复制 EXE，禁止覆盖，保留最新工作区工件并清理旧桌面构建目录。**EXE 落地即完工**：不在交付后重算未改动的 12 项基线、重跑未改动的夹具、反复润色文档，或为更新进度再次 commit / push；常规交付不逐版更新 [运行时兼容跟踪](runtime-compatibility.md)，架构或基线配方变更时在交付前一次同步提交。

验证结束后清理 `build/ruffle-patch-check`、`build/fixture-*`、`$env:TEMP\molehero-webview2-fixture-*` 和一次性探针、临时脚本、ZIP 与日志。不得启动游戏、Ruffle 或连接游戏服务器代替用户验证。
