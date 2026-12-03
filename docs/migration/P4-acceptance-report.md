# P4 验收报告

2026-12-03。对照 [P0 功能矩阵](feature-matrix.md) N01–N11、[兼容性矩阵](compatibility.md) 和原项目 v2.20.0 提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`。

## 渠道与合同

| 渠道 | 已实现 |
| --- | --- |
| Webhook | HTTP/HTTPS、多目标、Source 专属 ENV 与设置、旧 `FEISHU_WEBHOOK_URL` 回退。保留 Generic Feishu-post 形状和 AI提醒 标记。目标级结果使用索引，隐藏完整 URL 和对端自由文本。 |
| Feishu / Lark | Post 和 schema 2.0 Card、自定义模板、变量、美术资源 key、深浅主题、图标覆盖及本地图片说明降级。检查 `code`、`StatusCode` / `status_code`。 |
| DingTalk | 默认 Markdown，支持 `channels.webhook.dingTalkFormat: "text"` 保留旧形状。检查 `errcode`。 |
| WeCom | 保留 `msgtype: text` 和标记。检查 `errcode`。 |
| Telegram | 安全 HTML、常见 Markdown、原文/摘要、4096 UTF-16 单元预算及格式拒绝后的纯文本回退。沿用 ENV/JSON、HTTP/HTTPS CONNECT 代理和 `telegram-check` 只读查询。 |
| Email | SMTP AUTH、隐式 TLS、STARTTLS、自定义端口和收件人，返回消息 ID 及脱敏失败阶段。 |
| Gotify | `/message`、app token、通知类型优先级、本地化短标题和内容。HTTP 2xx 标记为已发送。 |
| Desktop | Windows WinRT Toast 优先，原生 Shell Balloon 回退，窗口不激活。macOS 系统通知和原 stdout 桥。Linux 通过 `notify-send` 走 Freedesktop。WSL 尝试 Windows Toast，Windows 接口不可用时尝试 Linux 桌面服务。 |
| Sound | 默认系统 TTS/提示音、指定本地文件、播放失败回退。自定义音频支持 0–100 音量，Windows 用 MCI，macOS 用 afplay，Linux 用 PulseAudio 播放工具，WSL 用 Windows 媒体接口。默认系统提示音沿用系统音量。 |
| AI Summary | OpenAI、Anthropic、Google、Qwen 和 DeepSeek 的 JSON/SSE 解析、旧 URL 后缀规则、请求时限和上下文/摘要长度限制。禁用、认证/模型失败、预算耗尽均可发原文。模型错误只报告稳定原因和状态码。 |

Feishu 卡片和图标映射来自上述 ISC 许可版本，根目录保留版权与许可文本。未重新分发原仓库的 `soft-5s.wav`。原 CLI 的默认音效依赖系统 TTS/提示音，本阶段沿用这些系统声音。用户指定的音频由用户环境提供。

## 配置与兼容差异

- DingTalk 默认改为 P4 指定的 Markdown，原来默认发文本。Feishu、DingTalk 与 WeCom 的 HTTP 2xx 必须有可识别的业务码才计作确认，缺码为结果未知。Generic 允许纯 HTTP 接收状态，同时识别结构化业务失败。
- Webhook 仍按目标顺序并单独汇总。HTTP 429/5xx 各目标最多补发两次，发送相同 `Idempotency-Key`。对端可能不支持此键。应用对传输结果未知的尝试停止重发，并在默认去重窗口内抑制同批重放。远端接收与本地 Claim 提交之间仍有进程中断窗口。HTTP 响应正文、Token 和完整 URL 不进入报告。
- 每次网络请求默认 10 秒，连接最多 3 秒，Webhook 整批默认 45 秒。可通过各网络渠道的 `timeoutMs` 和 `channels.webhook.deliveryTimeoutMs` 调整。超过整批期限且未开始的目标会单列。
- 摘要默认零等待。需要旧网络渠道等待行为时可设 `summary.deliveryBudgetMs`，范围 0–30000。点名 `summary-test` 会使用自己的请求时限等待模型。默认路径不会因为模型故障而延后正在投递的原文。
- `channels.email.secure` 保留隐式 TLS。非隐式连接默认按既有 SMTP 配置机会式升级，`channels.email.startTls: "required"` 要求升级，`"disabled"` 显式关闭升级。SMTP 确认表示服务器接收。Telegram HTTP 测试端点仅允许 loopback，常规端点使用 HTTPS。 [ureq 代理协议参考](https://docs.rs/ureq/3.5.2/ureq/struct.Proxy.html)
- Windows 未注册 AppUserModelID 时可能使用 Shell Balloon。使用已注册 ID 可设置 `DESKTOP_APP_USER_MODEL_ID` 或 `channels.desktop.appUserModelId`。原 WPF 弹窗布局和点击聚焦转交后续桌面阶段。macOS 授权由系统与打包宿主控制，CLI 能观察请求与进程错误，横幅显示和设置页授权交互需真机验证。 [Windows Toast 注册](https://learn.microsoft.com/en-us/windows/win32/shell/enable-desktop-toast-with-appusermodelid) · [macOS 系统通知](https://developer.apple.com/library/archive/documentation/LanguagesUtilities/Conceptual/MacAutomationScriptingGuide/DisplayNotifications.html) · [Freedesktop 通知规范](https://specifications.freedesktop.org/notification/latest/)

## 实际验证

| 检查 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | Windows 通过。 |
| `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | Windows 通过。 |
| `cargo test --offline --locked --workspace` | Windows 全工作区 67 项通过，含 14 项渠道与摘要测试。 |
| `cargo build --offline --locked --release --workspace` | Windows Release 构建通过。 |
| 原项目相关渠道、摘要与 P0 兼容性测试 | 初跑通过 73/75。将 Git 自带的 OpenSSL 加入测试进程 PATH 后，Telegram TLS 测试单独重跑通过。累计 74 项通过。余下的 WSL 测试使用 POSIX shebang 脚本模拟 `powershell.exe`，该夹具在 Windows 宿主上无法运行。 |
| `cargo check --offline --locked -p notify-channels -p notify-summary --all-targets --target <triple>` | 尝试 Linux x86-64 与 macOS ARM64。两者均在 `ring` 缺少目标 C 编译器时中止，仍需对应平台验证。 |

Mock 验证覆盖多目标顺序、429/5xx 重试、同一幂等键、部分成功去重、业务拒绝、连接失败、接收结果未知时抑制重发、Telegram 安全格式回退、HTTP 代理的 CONNECT、HTTPS 代理的 TLS 握手、SMTP 认证与收件人、要求 STARTTLS 时先升级再发送凭据、通道并发和慢摘要的原文降级。

真实 Bot、Webhook、SMTP、摘要账号及各平台桌面/音频可见效果作为可选验收，自动测试只使用本地模拟服务和无账号样本。Windows Toast 显示和输入焦点、macOS 通知权限、Linux 桌面服务及真实 WSL 回退仍待实机确认。

[渠道实现](../../crates/notify-channels/src/lib.rs) · [HTTP 与 SMTP 测试](../../crates/notify-channels/tests/delivery.rs) · [摘要实现与测试](../../crates/notify-summary/src/lib.rs)

本阶段停在人工 Review。
