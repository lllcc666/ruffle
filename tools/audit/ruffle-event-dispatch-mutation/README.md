# 事件监听器重入回归夹具

此夹具使用 Ruffle v0.8.0 上游测试框架。它覆盖四个不同优先级的监听器、重复注册、分发过程中添加和删除监听器、回调内重新分发同一事件、hasEventListener 查询和 stopImmediatePropagation。外层与嵌套分发分别检查其监听器快照。

将本目录复制到待测 Ruffle 源码的 tests/tests/swfs/avm2/molehero_event_dispatch_mutation/，在源码根目录运行：

```sh
cargo test --locked -p tests --test tests molehero_event_dispatch_mutation -- --nocapture
```

编译 ActionScript 需要 Java 和项目的 playerglobal；依赖已缓存时可加 --offline。对照不同源码时使用独立的 CARGO_TARGET_DIR。预期输出用于 Ruffle 版本之间的回归，并非新采集的 Flash Player 对照，也不能用于判断游戏帧率。
