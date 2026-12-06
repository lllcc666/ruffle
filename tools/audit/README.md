# AS3 静态审计脚本（历史导出工具）

本目录保存用于生成 [docs/audit-data/](../../docs/audit-data/README.md) 全量 120 份 TSV 统计表的只读静态分析脚本（`audit-*.js`）。

> 注：`audit-deployment-as3.js` 与 `audit-swf-multipage.js` 为已完成当轮全量审计的历史脚本，内部硬编码了归档前的文件路径与输入 SHA-256 校验，保留原始字节以备核查，不再作为日常运行入口。
