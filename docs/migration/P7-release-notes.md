# AI CLI Notify 2.20.0 Rust 候选版

- Rust CLI 和可选用户 Daemon 共用通知引擎。现有桌面布局、双语界面、主题和系统托盘交互继续由 Tauri/React 提供。打包运行无需 Node.js。
- 支持九种 AI 工具接入。Claude、Codex 和 Gemini Watch 使用原生文件事件，并在低频对账时恢复漏掉的变化。Hook 与 Watch 使用共享去重状态。
- 支持桌面、声音、Telegram、SMTP、Gotify 和 Webhook。摘要可独立配置，失败时仍可使用原任务输出。Daemon 恢复已入队任务，使用本机 IPC。
- 依赖修复覆盖内置 SQLite、桌面 Cookie/URL 解析，以及前端构建和本地化依赖。候选包仍有已知桌面供应链待审事项，并附依赖 SBOM、校验和和第三方许可归档。
- 钉钉默认 Markdown，可通过 `channels.webhook.dingTalkFormat: "text"` 恢复旧形状。Windows 系统通知使用 Toast 和 Shell 后备路径（v2.21 起改为原生 Win32 桌面卡片，声音使用原生 SAPI/Beep/MCI）。旧独立 Node 包装及交互配置向导暂无同名入口。

Windows x64 候选包已在本机构建。目标矩阵及待验证交互见 [P7 验收报告](P7-release-report.md)。现有用户请按[安装与迁移指南](../installation/README.md)备份并重装各来源的 Hook。
