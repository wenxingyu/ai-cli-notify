# AI CLI Notify

[English](README.md)

AI CLI Notify 在 AI 编程任务完成、失败或需要用户输入时发送通知。Rust 可执行文件提供独立 CLI 和可选的单用户 Daemon。桌面端使用 Tauri 和 React。已打包版本运行时无需 Node.js。

支持 Claude Code、Codex、Gemini CLI、OpenCode、ZCode、DeepSeek Harness、Grok CLI、Antigravity 和 Herdr。Watch 模式可读取 Claude、Codex 与 Gemini 会话日志。可按来源选择桌面通知、声音、Webhook（飞书/Lark、钉钉、企业微信及通用 HTTP）、Telegram、SMTP 和 Gotify。AI 摘要可独立启用。

## 快速开始

将 CLI 所在目录加入 PATH，或直接运行桌面应用旁的可执行文件。

```sh
ai-reminder paths
ai-reminder env-status --create-example
ai-reminder hooks status
ai-reminder hooks preview --target codex
ai-reminder hooks install --target codex
```

在桌面端的「通知渠道」配置并测试一个渠道。可用 `ai-reminder watch --sources codex` 监听历史会话文件，用 `ai-reminder daemon start` 启用持久化队列。Windows 文件名为 `ai-reminder.exe`。

## 构建与验证

```sh
cargo build --locked --release -p notify-cli -p notify-sources --bins
cargo test --locked --workspace
npm ci
npm run typecheck
npm run build:runtime -- --debug
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

Windows x64 宿主可用 `npm run dist:windows` 生成 NSIS 安装包。其他目标、配置复用、Hook 迁移和升级回退见[安装指南](docs/installation/README.md)。[P7 报告](docs/migration/P7-release-report.md)列出已验证产物、兼容差异及跨平台待验项。

## 文档

- [架构](docs/architecture/overview.md)
- [性能与复现命令](docs/performance/README.md)
- [迁移与上游兼容性](docs/migration/P7-compatibility-matrix.md)
- [故障排查](docs/troubleshooting/README.md)

项目以 ZekerTop 的 AI CLI Complete Notify v2.20.0 为兼容性基线，采用 ISC 许可。[原项目](https://github.com/ZekerTop/ai-cli-complete-notify) · [许可证](LICENSE)
