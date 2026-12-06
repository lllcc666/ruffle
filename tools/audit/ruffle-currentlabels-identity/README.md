# currentLabels 身份回归夹具

该夹具使用 Ruffle v0.8.0 上游测试框架，通过 ASC 和 swfasm 生成包含两个场景、四个标签的测试 SWF。它比较每次读取生成的数组、FrameLabel、Scene 对象身份，验证数组快照互不影响，并检查给只读标签属性赋值时的异常及原型读取行为。

将本目录复制到待测 Ruffle 源码的 `tests/tests/swfs/avm2/molehero_currentlabels_identity/`，在该源码根目录运行：

```sh
cargo test --locked -p tests --test tests molehero_currentlabels_identity -- --nocapture
```

测试框架编译 ASC 脚本需要 Java 和项目提供的 playerglobal；已有依赖缓存时可加 `--offline`。比较补丁前后版本时，请使用彼此独立的构建目录，避免误用其他版本的编译产物。

这是离线 Ruffle 回归测试；预期输出并非新的 Flash Player 实测结果，也不测量实际游戏帧率。
