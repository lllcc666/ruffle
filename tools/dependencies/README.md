# 本地构建依赖

`webview2-1.0.3595.46/` 是从 Microsoft 官方 NuGet 包
`Microsoft.Web.WebView2/1.0.3595.46` 解压的 SDK，供本项目 C++ 桌面客户端后续构建使用。
下载包 SHA-512 为：

```text
cce1e82cc057469ada77c116b9192957e83553c32fb794874dc7723148a81408b1d9d544e6eb4b61c2fe1ce99b6b8a705068f8f0e037eb39b556f7a093674fad
```

下载包临时副本已删除；解压后的 SDK、其中的许可证和声明保留在本机，不纳入游戏目录或 Git 发布。最终 EXE 静态链接该 SDK 的 WebView2Loader；运行仍依赖系统安装的 Microsoft Edge WebView2 Runtime。
