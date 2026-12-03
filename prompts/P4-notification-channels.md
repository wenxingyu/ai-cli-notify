# P4：Rust Notification Delivery Engine

## 目标

将原项目所有通知通道迁移到 Rust，并建立可扩展、异步、隔离的通知分发机制。

统一抽象可包含：
- send(notification)
- test_connection()
- validate_config()
- health_status()

接口需考虑不同渠道能力差异，不要强制所有渠道实现无意义功能。

## 1. 通道范围

依据 P0 功能矩阵迁移：
- Desktop
- Sound
- Webhook
- Feishu
- DingTalk
- WeCom
- Telegram
- Email
- Gotify

保留原 Payload、卡片模板、渠道识别规则、消息标记和配置兼容性。

## 2. Webhook

支持 HTTP/HTTPS、多 URL、Source 专属路由、Provider 识别、飞书卡片、钉钉 Markdown、企业微信及 Generic Webhook。

必须校验业务响应，不能把 HTTP 200 一律视为成功。设置连接/请求超时。凭证和完整 Webhook URL 不得进入日志。

## 3. Desktop

Windows：
- 优先原生 Toast
- 不依赖 PowerShell WPF
- 不抢占输入焦点

macOS：
- 使用系统原生通知接口
- 正确处理权限与授权状态

Linux：
- 支持 Freedesktop Notifications
- 桌面服务不可用时优雅降级

平台 API 可通过独立 crate 或 cfg 模块封装。不要为了“纯 Rust”引入不稳定或不必要的 FFI。

## 4. Sound

保留原有默认音效、自定义音频、音量、开关及各平台行为。检查 WSL 等场景的降级策略。音效资源必须审查许可证。

## 5. Email

保留原 SMTP 参数、TLS、安全配置、发送结果和错误诊断。

## 6. 并发与可靠性

多个通道并行投递。每个通道独立超时、错误隔离和重试策略。使用有界并发和有界队列，避免无限创建 Tokio Task。

明确哪些错误可重试，防止重复推送。区分“已接收”“已发送”“对端业务确认”。

## 7. AI Summary

作为可选模块迁移，保留原模型 API、URL 处理、超时、流式响应、输出长度限制、原文降级和错误诊断。

摘要失败不得阻止原始通知，也不得拖延基础通知路径。

## 8. 测试

使用 Mock HTTP Server 覆盖成功、业务失败、超时、网络异常、重试、并发和响应解析。真实 Token 测试必须是可选项，CI 不依赖真实账号。

## 交付

- notify-channels
- notify-summary
- 全部通知渠道
- 单元与集成测试
- 脱敏错误日志
- `docs/migration/P4-acceptance-report.md`

完成后停止，等待 Review。
