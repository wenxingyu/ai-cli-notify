# P7 安全与第三方许可

## 运行边界

| 范围 | 核对结果与限制 |
| --- | --- |
| IPC 权限 | Windows Named Pipe 采用限当前用户 SID 的 DACL，拒绝远程客户端，客户端核对服务端进程身份。POSIX Unix socket 在当前 UID 拥有的私有目录，原生运行待验。Frame 最大 1 MiB，协议有握手、版本、读取和连接限制。相同用户进程为可信边界。 [传输与契约](../architecture/daemon-ipc.md) |
| 文件权限与备份 | Daemon 拒绝共享、符号链接或重解析的私有目录。Standalone/Hook 配置读取限制常规文件，锁内以同目录临时文件写入、同步并原子替换，保留现有权限与原字节备份。已有设置、备份、日志和旧 ENV 仍依赖用户目录权限。凭据以明文兼容旧格式，备份同样按敏感数据处理。 [Storage](../../crates/notify-storage/src/lib.rs) · [配置测试](../../crates/notify-config/tests/config.rs) |
| Hook 命令 | 绝对路径，Windows 拒绝引号、换行、百分号和感叹号等不可安全插入的字符。POSIX 单引号转义。插件用 argv 启动原生进程。Windows 测试实际执行带空格及中文路径的 Hook，第三方内容不会被卸载器重写。 [Adapter](../../crates/notify-sources/src/adapter.rs) · [Hook 测试](../../crates/notify-sources/tests/hooks.rs) |
| 凭据及日志 | 渠道对 URL、Token 和对端自由文本做脱敏。Telegram 凭据状态只返回来源。授权的配置命令仍可读取完整设置，用户任务文本也可随本地持久队列、配置的渠道和可选摘要流转。备份及故障材料需单独控制访问。 [渠道测试](../../crates/notify-channels/tests/delivery.rs) · [IPC 队列](../architecture/daemon-ipc.md) |
| TLS | HTTPS 使用默认验证，Telegram 测试明文 endpoint 仅允许 loopback；真实代理路径有 HTTP CONNECT 和 HTTPS 握手测试。用户可配置明文 HTTP Webhook 或 Gotify。SMTP 支持隐式 TLS、机会升级和 `startTls: "required"`，也保留显式关闭选项。 [渠道测试](../../crates/notify-channels/tests/delivery.rs) · [渠道契约](P4-acceptance-report.md) |
| 桌面 | CSP 限制远程连接，允许 GitHub 版本查询。Tauri capability 开放选文件、弹框、通知和事件。未向 WebView 开放任意 shell、任意文件读取及执行权限。Windows NSIS 当前用户候选包未签名，不具发布身份背书。 [能力配置](../../src-tauri/capabilities/main.json) · [CSP](../../src-tauri/tauri.conf.json) |

## 依赖扫描

P7 使用 npm 官方 security advisory 端点及 Cargo Audit 0.23.0，RustSec 数据库提交 `9afcb8773b181437b23d6cb3bed67e416adb0e66`。npm 默认镜像不实现 audit 接口，复扫显式指定官方 Registry。Cargo Audit 关闭索引 yank 检查后用同一数据库快照复扫，以下结论限公告匹配。

```text
npm audit --registry https://registry.npmjs.org --json
cargo audit --no-yanked --no-fetch -d <rustsec-db> -f Cargo.lock --json
cargo audit --no-yanked --no-fetch -d <rustsec-db> -f src-tauri/Cargo.lock --json
cargo tree --locked --manifest-path src-tauri/Cargo.toml --target all -i quick-xml@0.38.4
cargo tree --locked --manifest-path src-tauri/Cargo.toml -i quick-xml@0.37.5
```

- npm 初扫 10 项，含 6 个 high。升级 Vite、PostCSS 等传递依赖及 i18next 至 26.7.2 后复扫 0 项。双语页面与自动化测试已复跑。
- CLI Rust 锁文件的 SQLite 修复升级到 `libsqlite3-sys 0.39.1`，复扫 0 项漏洞。桌面同时修复内置 SQLite、`cookie 0.18.3` 和 `url 2.5.9`。 [RustSec SQLite](https://rustsec.org/advisories/RUSTSEC-2026-0459.html) · [Cookie](https://rustsec.org/advisories/RUSTSEC-2026-0594.html) · [URL](https://rustsec.org/advisories/RUSTSEC-2026-0592.html)
- 桌面锁仍命中两个 quick-xml 拒绝服务公告，一共四个版本匹配。Windows 路径为 `tauri-plugin-notification → notify-rust → tauri-winrt-notification → quick-xml 0.37.5`。`quick-xml 0.38.4` 来自 plist，在 Windows x64 反向依赖查询无匹配，在全平台结果可见。未实证程序将不可信 XML 传入公告所述受影响接口，仍需升级依赖并在目标平台重验。 [属性解析公告](https://rustsec.org/advisories/RUSTSEC-2026-0194.html) · [命名空间公告](https://rustsec.org/advisories/RUSTSEC-2026-0195.html)
- Cargo Audit 也报告 chrono 停止维护，以及桌面全目标锁中的其它维护或健全性警告。警告与漏洞分别统计，原始扫描 JSON 保存在 `artifacts/p7`。

## 许可与分发材料

CLI 和桌面各生成 CycloneDX 1.6 SBOM，包含 Windows x64 Cargo 构建/运行图、前端 npm 锁图、版本、许可证声明、包校验值、依赖边和二进制 SHA-256。npm 构建/筛选范围大于浏览器 bundle 中实际使用的模块。归档包含可从已安装源目录提取的许可证与通知，包含通过 Cargo 锁校验的 MPL-2.0 源归档。CLI/Portable ZIP 中提供许可归档，NSIS 评审时随发行材料一起提供。

项目的 ISC 版权与许可保留。五个来源图标来自 LobeHub 的 MIT 资源，DeepSeek 的 SVG 及 MIT 文本来自固定上游提交。Codex/ZCode 图片被上游记作用户提供，作者联系/赞赏图片沿用原资产。公开分发前需确认这些图片的再分发授权。旧 `soft-5s.wav` 未被拷贝。 [项目许可](../../LICENSE) · [图标出处](../../src-ui/assets/sources/README.md)

`license-inventory.json` 标出了未自动提取到独立 notice 文件的包，区分当前主机有无包源以及构建/运行图。需查阅上游源码头、README 或源码归档并补齐义务，尤其是实际随产物分发的依赖。SBOM、当前第三方许可归档和 SHA-256 校验已经生成。公开发行的许可清关与代码签名仍待审核。
