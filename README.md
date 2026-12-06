# MoleHero Ruffle Desktop

基于 **Ruffle Desktop v0.8.0**（`lllcc666/ruffle` `molehero` 分支）与 **C++20 WebView2** 桌面宿主构建的《摩尔勇士》现代单 EXE 启动器。将生成的 `MoleHeroDesktop.exe` 放入原客户端目录即可自动加载同目录 `Client.swf`，支持原生 TCP 联机并复用 `%LOCALAPPDATA%\ruffle\SharedObjects` 既有存档。

## 新会话 30 秒速览

1. **本地不存 Ruffle Rust 源码**：Rust 改动保存在 `docs/ruffle-*.patch`，在 GitHub Actions 上基于固定 `v0.8.0` 累积编译；本地仅编译 `launcher/client/` C++ 宿主并把运行时打入单 EXE。
2. **先看版本横幅再看报错**：用户反馈实机问题时，第一时间核对 `%LOCALAPPDATA%\MoleHeroRuffle\Desktop\cache\log\host.log` 的 `runtime-sha256` 与当前 [运行时兼容跟踪](docs/runtime-compatibility.md)。
3. **直接用 GitHub 插件**：根目录已启用 Git Sparse-Checkout（`origin/molehero`），直接调用 `github_repo` / `github_run` / `github_api` / `github_task` 读写远端与追踪 CI。

## 当前交付（地图与战斗优化）

- **最近已交付桌面包**：`摩尔勇士桌面版-内存与帧优化-f2c86bd1.exe`（对应 [artifacts/MoleHeroDesktop.exe](artifacts/MoleHeroDesktop.exe)，28,169,728 字节；宿主 SHA-256 `f7a1ae0c1b8f1cca5227fb938f09a240341990a1e9dd248dd890ad69a9932622`）。
- **内嵌原生运行时**：配方 `f2c86bd1` / [Actions 47564808381](https://github.com/lllcc666/ruffle/actions/runs/47564808381)（原 `#01–#24` 补丁），运行时 SHA-256 `e2cb1f60442a6739167dd66ab37705fb5173e6c5a5a59795e684adff023aa74e`；托管编译、五项内嵌资源和 12 项原版输入基线已验证，实机收益待同场景量化。上一版 `bcdf47a5` 保留供对照。
- **最新待托管编译配方（含原 `#25–#28` 诊断与修复 + 仓库瘦身）**：
  - 原 28 份历史补丁已按目录域无损等价合并为 **6 份有序子系统补丁**（最终源码目录树哈希 100% 一致，消除跨补丁重复 hunk 冲突），包含透明 `HardLight` 除零修复、`currentLabels` 场景名分配省略，以及慢离屏绘制（`#27`）与慢位图读回（`#28`）分段 CPU 墙钟探针。
  - 已移除废弃的 WASM WebView2 双重编译工作流、旧版纯 Win32 外壳与 `legacy` 脚本，并为 [build-ruffle-native.yml](.github/workflows/build-ruffle-native.yml) 增加 `workflow_dispatch` 手动触发入口，待远端仓库恢复 GitHub Actions 后即可一键构建新运行时并落地观察日志。

## 上一交付基线（第四版 · 显存与离屏优化）

| 项 | 值 |
|---|---|
| 历史版本记录 | 对应客户端目录 `摩尔勇士桌面版-显存与离屏优化.exe`（28,157,440 字节，已被上方新版取代） |
| 宿主 EXE SHA-256 | `a805fa822323890783820b008abfe4e2d29903af22e190768349a9ecd54a7f6d` |
| 内嵌原生运行时 | `runtime/native/aa5b56dacfa819a7ebbe5394fdb7436fbc5b5500/`（历史已清理，27,661,824 字节） |
| 运行时 SHA-256 | `c3f243a5945def7bcb08aa513a75d3a649ae9d3c2c724e7a668b8f603c7ff363` |
| 配方提交 / CI | `aa5b56da` / [Run 47541923946](https://github.com/lllcc666/ruffle/actions/runs/47541923946)（17 份有序补丁） |
| 验证状态 | 托管编译通过 + PE 内嵌资源（1001–1005）校验通过；待用户实机联机验证 |

## 仓库目录全景

| 目录 / 文件 | 用途 | Git / 清理说明 |
|---|---|---|
| [AGENTS.md](AGENTS.md) | 新会话入口：架构、Git/GitHub 插件、补丁铁律与交付边界 | 规范文档 |
| [launcher/client/](launcher/client/README.md) | 现行 WebView2 C++20 桌面宿主、HTML UI、`RUFFLE-LICENSE.md` 与离线导航夹具 | 跟踪于 `molehero` |
| [docs/](docs/runtime-compatibility.md) | 核心文档（开发指南、桌面说明、兼容跟踪）+ 6 份有序子系统补丁 `ruffle-*.patch`（无损涵盖原 `#01–#28`） | 文档与补丁 |
| [docs/as3-reference/](docs/as3-reference/README.md) | 原版 SWF 定点反编译证据（28 个类 + AS3 分析报告） | `.gitignore` 本地只读证据 |
| [docs/audit-data/](docs/audit-data/README.md) | 原版客户端全量静态清单、TSV 统计表（120 份）与输入基线 | `.gitignore` 本地只读数据 |
| [docs/archive/](docs/archive/README.md) | 历史阶段文档与 2026-12-05 完整兼容流水账 | `.gitignore` 本地历史归档 |
| [tools/](docs/development.md) | Actions 原生构建配方、补丁与本地 Cargo 校验脚本、工件安装器、PE 资源校验脚本 | 跟踪于 `molehero` |
| [tools/audit/](tools/audit/README.md) | AS3 静态审计脚本、HardLight WGSL/像素校验器与独立回归夹具 | 跟踪于 `molehero` |
| `runtime/` / `artifacts/` / `build/` | 活跃原生运行时、最新单 EXE、MSVC CMake 编译目录 | `.gitignore` 本地产物 |

## 文档导航

- [AGENTS.md](AGENTS.md) — 新会话必读规则与快速分流
- [docs/development.md](docs/development.md) — GitHub 插件查询、补丁累积预演、Actions 取包与 CMake 编译全流程
- [docs/runtime-compatibility.md](docs/runtime-compatibility.md) — 兼容问题总览、28 份补丁冲突矩阵、日志排查法与下一步候选
- [docs/desktop-webview2-client.md](docs/desktop-webview2-client.md) — WebView2 宿主协议、PE 资源、命令行参数与版本演进
