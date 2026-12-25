# P7 兼容性验收矩阵

逐行对应 P0 的 [53 项能力](feature-matrix.md)及[线上契约](compatibility.md)。通过表示现有 Windows 证据覆盖该行的核心验收行为。部分通过包括有意协议差异和仍缺验证的行为。未实现表示找不到对应运行入口。原版差分基线为 v2.20.0 的 `c881bcc`。Source 客户端样本的实采与重建出处见 [P2 fixture 清单](../../tests/fixtures/p2/README.md)。

## CLI 与配置

| P0 | 结论 | 验收及差异 | 证据 |
| --- | --- | --- | --- |
| C01 | 部分通过 | help、短参/长参、未知命令、双流和退出码有回归。完整帮助与错误文案仍缺逐字节差分。 | [CLI](../../crates/notify-cli/tests/cli.rs) |
| C02 | 通过 | 时间记录与消费、不同结果、阈值和 force 可回放。 | [CLI](../../crates/notify-cli/tests/cli.rs)、[State](../../crates/notify-state/tests/state.rs) |
| C03 | 部分通过 | 手工、Hook stdin、强制、阈值、JSON、重复和不同路径有覆盖。旧人读及所有失败分支尚无字节级对照。 | [CLI](../../crates/notify-cli/tests/cli.rs)、[Contract](compatibility.md) |
| C04 | 部分通过 | 继承 stdio 和失败码已接入，测试保留子进程退出码。各 shell 引号和信号转发仍缺实机差分。 | [CLI](../../crates/notify-cli/tests/cli.rs)、[运行时](../../crates/notify-cli/src/runtime.rs) |
| C05 | 部分通过 | 三类 Watch 来源、文件路径和日志有覆盖。默认原生文件事件，间隔参数控制对账而非固定轮询节奏。跨平台信号终止待验。 | [Watch](../../crates/notify-watch/tests/watch.rs)、[P3](P3-acceptance-report.md) |
| C06 | 通过 | 路径 JSON 和缺日志场景已有命令测试，命令可在无通知凭据时执行。 | [CLI](../../crates/notify-cli/tests/cli.rs) |
| C07 | 通过 | 浅配置 patch、旧版、BOM/UTF-16、备份和扩展键保留。 | [配置](../../crates/notify-config/tests/config.rs)、[CLI](../../crates/notify-cli/tests/cli.rs) |
| C08 | 通过 | ENV 优先级、示例幂等和路径候选。状态诊断使用来源字段。 | [配置](../../crates/notify-config/tests/config.rs)、[CLI](../../crates/notify-cli/tests/cli.rs) |
| C09 | 部分通过 | 本地 opener 负责打开文件/活动日志，桌面入口校验路径和 URL。真实系统 opener 的 Unicode、失败及当前日志跳转待验。 | [运行时](../../crates/notify-cli/src/runtime.rs)、[桌面服务](../../src-tauri/src/service.rs) |
| C10 | 部分通过 | 默认及显式目标、预览无写入、真实 Windows shell 解析覆盖。九类异常结果仍有 schema/文案差异。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[P2](P2-acceptance-report.md) |
| C11 | 部分通过 | 安装、卸载、第三方保留与备份有回归。DeepSeek Desktop mount 和 Herdr 真服务待验，旧人读/错误字段有差异。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[P2](P2-acceptance-report.md) |
| C12 | 部分通过 | 只读探测、Telegram 认证和脱敏有实现及 mock，正式 Bot 未试。原版全部失败响应的逐键对照待验。 | [渠道](../../crates/notify-channels/tests/delivery.rs)、[P4](P4-acceptance-report.md) |
| C13 | 通过 | 本地模型服务、JSON 结果和故障降级。 | [CLI](../../crates/notify-cli/tests/cli.rs)、[摘要](../../crates/notify-summary/src/lib.rs) |
| C14 | 未实现 | 上游四个 Node 独立包装及 readline 向导没有保留原入口。主 CLI 和桌面设置仍可用于配置/测试各渠道。 | [旧命令](legacy-commands.md)、[现有 argv](../../crates/notify-cli/src/args.rs) |
| C15 | 部分通过 | 兼容配置、旧 ENV 和默认值经过隔离测试；P4/P6 增加参数与安全默认值，原 schema 的逐键差分待验。 | [配置](../../crates/notify-config/tests/config.rs)、[P4](P4-acceptance-report.md) |
| C16 | 部分通过 | 日志、当前文件、提示及配置保留逻辑已迁移。24 小时冷却、跨日轮转及清理的端到端测试待补。 | [Watch CLI](../../crates/notify-cli/src/watch.rs)、[Watch 契约](../architecture/watch-engine.md) |

## Source 与 Watch

| P0 | 结论 | 验收及差异 | 证据 |
| --- | --- | --- | --- |
| S01 | 通过 | Claude Stop transcript、SDK 默认过滤及可配置放行有客户端实采及回放。 | [P2](P2-acceptance-report.md)、[Hook](../../crates/notify-sources/tests/hooks.rs) |
| S02 | 通过 | Claude 工具周期、静默窗口、SDK 和 sidechain 子 Agent 过滤，最终回复发一次。 | [Watch](../../crates/notify-watch/tests/watch.rs)、[Hook](../../crates/notify-sources/tests/hooks.rs) |
| S03 | 部分通过 | Codex 计时、Stop/Prompt、实际系统 shell、并发和损坏 payload 有覆盖。官方 Hook stdin 与信任交互仍需实采。 | [CLI](../../crates/notify-cli/tests/cli.rs)、[P2](P2-acceptance-report.md) |
| S04 | 通过 | 显式 `task_complete`、回退候选升级为权威完成；实采 Codex JSONL 回放。 | [Watch](../../crates/notify-watch/tests/watch.rs)、[Hook](../../crates/notify-sources/tests/hooks.rs) |
| S05 | 通过 | 100 Session、同文本隔离、冻结 mtime 增长、Fork 回放、父子/guardian 与按 Session 的活跃 goal。 | [Watch](../../crates/notify-watch/tests/watch.rs) |
| S06 | 通过 | Codex 同步输入与异步 ACK 的状态分离，等待时抑制完成，后续 Turn 恢复。 | [Watch](../../crates/notify-watch/tests/watch.rs)、[Core](../../crates/notify-core/src/lib.rs) |
| S07 | 部分通过 | SQLite/WAL、TUI 和可恢复 WARN 用本地 DB 夹具回放。最新正式客户端库格式及 auto 切换待验。 | [Watch](../../crates/notify-watch/tests/watch.rs)、[P3](P3-acceptance-report.md) |
| S08 | 部分通过 | Gemini 旧配置两形态、AfterAgent stdout、snapshot 切换和 Hook/Watch 共享 Claim。真实 Gemini 客户端待验。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[CLI](../../crates/notify-cli/tests/cli.rs) |
| S09 | 部分通过 | OpenCode idle/status/error 与 ESM 端到端桥接已有替身。真实 OpenCode/Bun 运行待验。 | [插件回归](../../tests/integration/p2-plugin-bridges.test.cjs)、[Hook](../../crates/notify-sources/tests/hooks.rs) |
| S10 | 部分通过 | Herdr 正常/阻塞、保留用户数据、重连和 ownership 有替身。真实 Herdr host 待验。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[P2](P2-acceptance-report.md) |
| S11 | 部分通过 | ZCode 计时、Stop 去重、静默 stdout 和卸载保留配置有测试。真实 runner 重启后加载待验。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[P2](P2-acceptance-report.md) |
| S12 | 部分通过 | DeepSeek Harness observer、主回合判定、ESM 实际执行及保留用户改动有覆盖。真实 Harness 与 macOS Desktop mount 待验。 | [插件回归](../../tests/integration/p2-plugin-bridges.test.cjs)、[Hook](../../crates/notify-sources/tests/hooks.rs) |
| S13 | 部分通过 | Grok Prompt/Stop、父子过滤和旧兼容轨道有自动覆盖。真客户端重载与信任待验。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[P2](P2-acceptance-report.md) |
| S14 | 部分通过 | Antigravity idle/原因/公开输出与 allow stdout 回放。真实客户端正常/异常结束待实采。 | [Hook](../../crates/notify-sources/tests/hooks.rs)、[P2](P2-acceptance-report.md) |
| S15 | 通过 | Codex 跨进程 Claim、Gemini Hook/Watch、Daemon 双路径去重、崩溃恢复与失败释放。远端接收之后仍存在本地提交窗口。 | [CLI](../../crates/notify-cli/tests/cli.rs)、[Daemon](../../crates/notify-cli/tests/daemon.rs)、[State](../../crates/notify-state/tests/state.rs) |
| S16 | 通过 | 原生回调、多根、丢失对账、重附加、半行、截断、同长度换代和大文件边界。 | [Follower](../../crates/notify-parser/tests/follower.rs)、[Watch](../../crates/notify-watch/tests/watch.rs) |

## 渠道、摘要、桌面与发行

| P0 | 结论 | 验收及差异 | 证据 |
| --- | --- | --- | --- |
| N01 | 部分通过 | 路由、阈值、标题和时长有测试；各渠道完整本地化、格式、错误类别仍需全量原版差分。 | [配置](../../crates/notify-config/tests/config.rs)、[P4](P4-acceptance-report.md) |
| N02 | 部分通过 | Feishu Lark Post/Card、模板和图片变量、业务码、原文/摘要有验证；缺业务码走未知结果，真服务待验。 | [Webhook](../../crates/notify-channels/src/webhook.rs)、[P4](P4-acceptance-report.md) |
| N03 | 部分通过 | DingTalk 默认 Markdown，配置 `dingTalkFormat: "text"` 恢复旧格式。WeCom、Generic、目标顺序、重试有测试；完整 URL/raw response 不再暴露。 | [渠道测试](../../crates/notify-channels/tests/delivery.rs)、[P4](P4-acceptance-report.md) |
| N04 | 通过 | HTML、纯文本回退、代理 CONNECT、TLS、认证诊断已用模拟端点覆盖。 | [渠道测试](../../crates/notify-channels/tests/delivery.rs) |
| N05 | 通过 | SMTP AUTH、收件人、消息 ID 与 required STARTTLS 校验。 | [渠道测试](../../crates/notify-channels/tests/delivery.rs) |
| N06 | 通过 | Gotify 请求、优先级、状态及与 webhook 并发，未使用正式凭据。 | [渠道测试](../../crates/notify-channels/tests/delivery.rs)、[P4](P4-acceptance-report.md) |
| N07 | 部分通过 | v2.21 起 Windows 统一使用原生 Win32 桌面卡片（取代旧 WPF 浮窗与 Toast/Shell Balloon）；卡片渲染已有自动测试，实机通知呈现、点击回焦、macOS/WSL/Linux 验证待补。 | [P4](P4-acceptance-report.md)、[P6](P6-acceptance-report.md)、[平台渠道](../../crates/notify-channels/src/platform/windows/popup.rs) |
| N08 | 部分通过 | v2.21 起 Windows 使用原生 SAPI/Beep/MCI；系统 TTS/提示音及自定义文件实现。旧音频未带入，各平台实机回退与声音听感待验。 | [平台渠道](../../crates/notify-channels/src/platform.rs)、[P4](P4-acceptance-report.md) |
| N09 | 部分通过 | 五类摘要 provider 契约和原文降级。默认零等待，恢复旧行为需设置 `summary.deliveryBudgetMs`。 | [摘要](../../crates/notify-summary/src/lib.rs)、[渠道测试](../../crates/notify-channels/tests/delivery.rs) |
| N10 | 通过 | 并发、部分成功、明确失败重试、结果未知策略、Claim 释放和恢复均覆盖。 | [渠道测试](../../crates/notify-channels/tests/delivery.rs)、[Daemon](../../crates/notify-cli/tests/daemon.rs) |
| N11 | 部分通过 | 已实现旧 Feishu ENV 回退；独立通知包装未迁移，穿戴终端依赖手机渠道，实机显示待验。 | [P4](P4-acceptance-report.md)、[旧命令](legacy-commands.md) |
| D01 | 通过 | 首次引导、导航、加载态、配置错误与重试、ENV 指引有 UI 回归。 | [页面对照](P6-visual-regression.md) |
| D02 | 部分通过 | 设置页布局，revision 冲突、保留其它修改和真实 Windows WebView→HTTP。实际各渠道与设备测试待验。 | [桌面服务](../../src-tauri/src/service.rs)、[原生测试](../../tools/desktop-native-smoke.mjs) |
| D03 | 部分通过 | Watch 租约、后台隐藏、状态、日志读/清空、Daemon 重新登记有覆盖。全量 CLI 日志与 500 行 cap 的真机差分待验。 | [P6](P6-acceptance-report.md)、[原生测试](../../tools/desktop-native-smoke.mjs) |
| D04 | 部分通过 | 页面、Hook 安装与状态、手工命令；DeepSeek macOS mount 和安装后真实宿主加载待验。 | [P6](P6-acceptance-report.md)、[P2](P2-acceptance-report.md) |
| D05 | 部分通过 | Herdr 页面和本地替身的启用/重连已覆盖，真实 Herdr 主机待验。 | [页面对照](P6-visual-regression.md)、[Hook](../../crates/notify-sources/tests/hooks.rs) |
| D06 | 部分通过 | Summary、测试与 Telegram 诊断页面，通道模拟和原生按钮环境已覆盖。真实服务以及 macOS 通知 marker 待验。 | [P4](P4-acceptance-report.md)、[P6](P6-acceptance-report.md) |
| D07 | 部分通过 | Windows 隐藏/恢复、静默重启、单实例、退出及 Watch 租约。系统登录触发、菜单交互和 macOS Dock 待验。 | [原生测试](../../tools/desktop-native-smoke.mjs)、[P6](P6-acceptance-report.md) |
| D08 | 通过 | 两语言、主题状态、重开、布局与截图差分。 | [页面对照](P6-visual-regression.md) |
| D09 | 部分通过 | 关于页和手动检查保留，链接白名单。在线 stable release 对照与全部失败模式待复核。 | [页面对照](P6-visual-regression.md)、[更新 hook](../../src-ui/hooks/useUpdateCheck.ts) |
| D10 | 部分通过 | Windows x64 NSIS 和便携构建，Rust sidecar 包在本机验证。签名、原版覆盖升级及其它五种目标原生验收待完成。 | [安装](../installation/README.md)、[P7 报告](P7-release-report.md) |

明确的未迁移项是旧 standalone Node 命令和交互式配置向导、原始音频资源以及旧打包内的 Node 运行时。后者由 Rust 可执行文件接替，属于发行资产变更。旧 WPF 浮窗样式未原样迁移，v2.21 使用原生 Win32 桌面卡片替代（见 N07）。早期 P0 设计说明中的 Daemon 日志订阅和配置/Hook 管理 IPC 命令没有实现为 Daemon RPC，当前 Tauri 服务直接管理这些功能。 [Daemon 协议](../architecture/daemon-ipc.md) · [桌面集成](../architecture/desktop-integration.md)
