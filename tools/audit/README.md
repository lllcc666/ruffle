# tools/audit/ — 历史静态审计归档

本目录现在是**归档区**，不再承载日常工具入口。日常命令在 [tools/mh.ps1](../mh.ps1)，
帧诊断与采样在 [tools/perf/](../perf)，离线校验在 [tools/tests/](../tests)，
可复用夹具在 [tools/fixtures/](../fixtures)。

## 当前内容

| 路径 | 说明 |
|---|---|
| [legacy/](legacy/) | 6 个历史只读静态审计脚本（`audit-*.js`），用于追溯 [docs/audit-data/](../../docs/audit-data/README.md) 中 120 份 TSV 的生成过程。`audit-deployment-as3.js` 与 `audit-swf-multipage.js` 硬编码了归档前的输入路径与 SHA-256，保留原始字节以备核查，不是日常运行入口。 |

## 迁移去向

| 原位置 | 新位置 |
|---|---|
| `summarize-frame-diagnostics.ps1`、`compare-frame-diagnostics.ps1`、`sample-client-resources.ps1` | [tools/perf/](../perf) |
| `test-mh.ps1`、`test-frame-diagnostics.ps1`、`test-client-resources.ps1` | [tools/tests/](../tests) |
| `ruffle-currentlabels-identity/`、`ruffle-event-dispatch-mutation/`、`hardlight-wgsl-validate.rs`、`hardlight-pixel-test.rs`、`HARDLIGHT.md`、`Cargo.toml`、`Cargo.lock` | [tools/fixtures/](../fixtures) |
| `FRAME-DIAGNOSTICS.md` | 已提升为 [docs/workflows/frame-diagnostics.md](../../docs/workflows/frame-diagnostics.md) |

帧诊断的日常入口是 `mh.ps1 report`，它会自动同时给出整段与等长启动窗口的全 7 阶段统计。
