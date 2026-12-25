# 功能矩阵

基线 v2.20.0 / `c881bcc`。每行明确原始模块、输入输出和可观察规则。优先级按迁移阻断性标为 高/中。测试列的名称是源文件简写（后缀 `.test.js`）或待验证编号。运行结果见[测试基线](test-baseline.md)。Crate 名省略 `notify-`，依赖按边界列出，完整图见[架构](../architecture/overview.md)。

## CLI 与配置

| ID | 原始模块 | 功能与输入 → 输出 | 业务规则 | Rust 模块及依赖 | 对应测试 | 优先级 | 验收标准 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| C01 | ai-reminder.js / args.js / cli.js | help / 无命令 / argv → 中文帮助或失败 | 双横线、别名、truthiness、未知命令 1 | cli → config | CLI-01, V01 | 高 | stdout/stderr/exit 可逐字节对照 |
| C02 | cli.js / state.js | start/stop：source、cwd、task → 计时与渠道结果 | source::cwd 覆盖开始，stop 消费，缺耗时受阈值 | cli → store/core/channels | CLI-02, V02 | 高 | 计时、重复 stop、不同 cwd 与阈值一致 |
| C03 | cli.js / engine.js | notify：时长、文本、Hook 输入 → 通知或跳过 | minutes 优先；force/skip-dedupe 及 Source 专门分流 | cli → sources/core | 源 CLI tests，CLI-01 | 高 | 各入口退出码、stdout、选择渠道一致 |
| C04 | cli.js | run：argv → 继承子 stdio、耗时提醒、退出码 | Windows ComSpec fallback、自动任务标题 | cli → core | V02 | 高 | 参数引号、失败、信号与包装提醒一致 |
| C05 | cli.js / watch.js | watch：Source/间隔/quiet → 日志流与自动提醒 | all 只展开三种 Watch Source；信号清理 | cli → watch | watch-*，V03 | 高 | 选源、日志和可中断性一致 |
| C06 | cli.js / paths.js | paths → 七字段 JSON | 无日志 latest 为空、轻量启动 | cli → config | cli-open-watch-log，CLI-01 | 高 | key/路径、无通知初始化 |
| C07 | cli.js / config.js | config/--set → 设置 JSON | 写入顶层浅 patch 后 normalize，其它见协议 | cli → config/store | config-summary-timeout，CLI-02 | 高 | 默认、旧版、BOM、未知字段与浅 patch 差分 |
| C08 | cli.js / bootstrap.js / env-setup.js | env-status/--create-example → 状态/示例 | ENV 候选、模板不覆盖、无敏感值 | cli → config | bootstrap-env, env-setup | 高 | 环境优先级、状态及路径一致 |
| C09 | cli.js | open-file/open-watch-log → 系统 opener + JSON | 文本打开、日志 fallback 到数据根、失败向 stderr | cli → config/platform | cli-open-watch-log | 中 | Unicode 和最新日志只一次进程，失败码一致 |
| C10 | cli.js / hooks.js | hooks status/preview → JSON 或片段 | 通用不运行 Herdr；显式可查 Herdr/Grok/Antigravity；默认 preview Claude | cli → sources | 各 install suites，CLI-01 | 高 | 每个 target shape 与无副作用通过 |
| C11 | cli.js / hooks.js / deepseek-desktop.js | hooks install/uninstall/mount → 文本或 JSON | 仅 DeepSeek 可 mount；结构化字段按 target | cli → sources/config | 各 install suites, V04 | 高 | 幂等、他人数据、退出和失败字段一致 |
| C12 | cli.js / telegram.js | telegram-check → 身份与聊天诊断 | getMe 后才 getChat，无发送；失败 1 | cli → channels | telegram-notification，telegram-cli-integration | 高 | 凭据脱敏、认证失败不探测 chat |
| C13 | cli.js / summary.js | summary-test/--notify → 诊断 JSON、可选送达 | 失败摘要也有 JSON；通知使用原诊断并跳过二次摘要 | cli → channels/core | summary-test-cli | 中 | stdout 单份 JSON，所有失败分支可区分 |
| C14 | 根独立脚本 / setup-wizard.js | 兼容通知包装、交互配置 → 文本/设置 | 保留脚本 flag、向导 v2 配置与 .env | cli → config/channels | V05 | 中 | 逐个脚本重放输入输出，设置可被新 CLI 读 |
| C15 | config.js / legacy-config.js / paths.js | settings/env/state → normalized config | 版本、编码、兼容开关、路径别名与优先级 | config → core | bootstrap-env, env-setup, config-summary-timeout, CLI-02 | 高 | 逐键比较 normalized JSON 和实际路由 |
| C16 | hook-reminder.js / watch-log.js | Watch 启动 → 缺安装提示/日期日志 | 来源筛选、24h 冷却、保留期、quiet | watch → sources/config | herdr-hook-install, V03 | 中 | 冷却、跨日轮转、磁盘与 UI 格式 |

## 所有 Source

| ID | 原始模块 | 功能与输入 → 输出 | 业务规则 | Rust 模块及依赖 | 对应测试 | 优先级 | 验收标准 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| S01 | hooks.js / hook-context.js | Claude Stop payload/transcript → 完成、错误或忽略 | 显式/首段 SDK 过滤；最后助手内容、尾读 fallback、错误识别、可配置延迟；保持 force Hook | sources::claude → core/config | claude-sdk-session-filter, V04 | 高 | SDK 开关、主会话、失败格式和输出体对照 |
| S02 | watch.js | Claude projects JSONL → quiet 完成或确认 | 仅最新；忽略 sidechain，tool_use/tool_result 取消定时器，最终正文方可完成 | sources::claude + watch → core | claude-sdk-session-filter; W-CLAUDE | 高 | 多次工具循环只提醒一次，输出来自最终文本 |
| S03 | codex-hook.js / hooks.js | Codex UserPromptSubmit/Stop → 计时/完成 | transcript 扫描匹配 turn timing/goal；subagent 停止、延迟异步 Stop 仍用完工时刻，冻结时长 | sources::codex → store/core | codex-hook-{context,cli,install} | 高 | 同文本跨 Session/Turn 独立，malformed hook 保底 JSON |
| S04 | watch.js | Codex JSONL → task_complete 或 fallback | 优先 explicit completion；token grace、final_answer/空 phase quiet；按 turn 收集正文和时长 | sources::codex + watch → core | watch-codex-multi-session, notification-delivery-recovery | 高 | 有/无 last_agent_message，候选/明确结束竞争 |
| S05 | watch.js | Codex 多 Session/父子/goal/Fork → 独立状态 | Top-N；增长胜过陈旧 mtime；首块读 metadata；过滤子 Agent/guardian；active/paused goal 抑制；Fork 历史与 live 分开 | watch + sources::codex → core/store | watch-codex-{multi-session,growing-session}, W-CODEX | 高 | 同 cwd、并发、缺 settings boundary、大头 metadata、批量继承回放 |
| S06 | watch.js | Codex request_user_input → 确认/等待/恢复 | 工具判定优先，抑制 spinner/问号误报；异步 ACK 保持等待、同步答案不结束别的请求 | sources::codex → core | watch-codex-async-lifecycle, watch-codex-multi-session | 高 | 两个待确认互不干扰、成功/失败抑制一致 |
| S07 | watch.js | Codex TUI/SQLite/WAL → 失败或完成 fallback | 可恢复后台 WARN 不发送；auto 先 JSONL，SQLite 扫描可识别片段；保留专用状态 | watch/sources::codex → core | watch-codex-tui-failure, V06 | 高 | real DB/WAL、切换和失败分类可重放 |
| S08 | hook-context.js / hooks.js / watch.js | Gemini AfterAgent + session JSON → 完成或确认 | JSON stdout；snapshot 文件/用户切换清正文；内容+Session scope 跨 cwd 去重 | sources::gemini + watch → core/store | engine-hybrid-routing, gemini-hook-{install,stdout}, watch-gemini-content-reset | 高 | real 两条路径同回合一次，跨 Session 各自送达 |
| S09 | hooks.js / hook-context.js | OpenCode 全局 ESM plugin → 完成/错误 | status idle / session.idle / session.error；提取 sessionID、错误、公开助手输出，近时间窗口对相同事件、Session、错误去重 | sources::opencode → core | opencode-hook | 高 | 各三种事件、内部片段与重复、脚本安装所有权 |
| S10 | hooks.js / hook-context.js | Herdr done/blocked → 完成/错误 | 验证 herdr-plugin 来源，OpenCode 不消费；独立开关；桥通知在外部执行 | sources::herdr → config/core/channels | herdr-hook-{install,context}, herdr-gotify-title | 高 | 升级/reconnect、无服务、状态/错误与标签保持 |
| S11 | hooks.js / zcode-timing.js / hook-context.js | ZCode UserPromptSubmit/Stop → 时长/完成 | 仅 Hook；选 session/cwd fallback，锁定首个 Stop 时长，重复键包含开始戳 | sources::zcode → core/store | zcode-{hook-context,hook-install,engine-routing} | 高 | 正负阈值、重放、force 禁用、空 stdout |
| S12 | deepseek-{plugin,hook,desktop}.js | Harness observer → TurnEnd payload/安装注册 | 直接用户主回合成功、局部观察用户消息和可见输出，屏蔽自动/子 Agent/目标活动；每 Session/Turn 去重 | sources::deepseek → core/store/platform | deepseek-{plugin,hook-context,hook-cli,plugin-install,desktop,webhook} | 高 | bundle ESM、native 注册、强制/并发/卸载保护 |
| S13 | grok-hook.js / grok-hook-config.js | Grok prompt/stop → 计时/完成 | session+prompt、原 timestamp、主会话、异常/不相关事件抑制；兼容 Claude stop 防双发 | sources::grok → core/store | grok-hook-{cli,install} | 高 | 并发、重试、共存及静默 stdout |
| S14 | antigravity-hook.js / antigravity-hook-config.js | Antigravity pre/idle stop → 完成或 allow | conversation+本轮起点，正常结束且 fullyIdle，必要时读同回合 transcript 公开回复 | sources::antigravity → core/store | antigravity-hook-{cli,install} | 高 | 异常/后台任务/重复、stdout allow、保留外来配置 |
| S15 | watch.js / state.js / codex-notification-claim.js | 所有 Watch/Hook mapped events → 去重与恢复 | hybrid 允许双路径；Watch-only 筛三种；共享键或 fingerprint；租约与失败 owner 恢复 | core + store | engine-hybrid-routing, codex-engine-claim, codex-notification-claim, I-DELIVERY | 高 | 每种 key 隔离；同回合竞争、进程退出、Windows rename 处理 |
| S16 | watch.js JsonlFollower | 发现/追加/截断/重新附加 → 有序记录 | byte offset、尾行、截断清空、seed 有限、丢失事件由定时重扫自然覆盖，存在 identity 风险 | watch → sources/store | W-JSONL, V07/V08 | 高 | 部分行、截断、同名换代、事件丢失与顶出再入均有可重放断言 |

## 投递、摘要与平台

| ID | 原始模块 | 功能与输入 → 输出 | 业务规则 | Rust 模块及依赖 | 对应测试 | 优先级 | 验收标准 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| N01 | engine.js / format.js / project-name.js | 来源、cwd、duration、kind → title 和渠道任务 | 来源和全局 AND，阈值，Asia/Shanghai 时间、项目名与 duration 规整 | core/channels → config | engine-hybrid-routing, I-DELIVERY | 高 | 开关、时间、标题及不同错误类别一致 |
| N02 | notifiers/webhook.js | Feishu/Lark → 卡片或 post | card 模板主题/logo；摘要优先和输出限制；识别服务业务错误 | channels::webhook → config | webhook-feishu-card, webhook-local-images, webhook-output-options | 高 | payload、可见错误、原文及图片键一致 |
| N03 | notifiers/webhook.js | DingTalk/WeCom/Generic → JSON HTTP | 主机名检测、标记一次、独立 URL 结果；同渠道 URL 顺序发送，429/5xx 两次补发 | channels::webhook → config | webhook-source-routing, webhook-output-options, notification-delivery-recovery | 高 | Feishu/DingTalk/WeCom/Generic 业务响应、fallback 和重试矩阵 |
| N04 | notifiers/telegram.js | Bot/chat/proxy/message → sendMessage | HTML 安全格式、内容截断、格式拒绝才纯文本回退、HTTP/HTTPS proxy CONNECT | channels::telegram → config | telegram-notification, telegram-cli-integration | 高 | 401 脱敏、代理、Markdown 与 fallback 严格一致 |
| N05 | notifiers/email.js | SMTP 设置 → 主题/文本/messageId 或 error | TLS、必填字段、ENV 优先，transport 失败独立 | channels::smtp → config | V09 | 高 | mock SMTP 捕获认证、收件人、TLS、错误 |
| N06 | notifiers/gotify.js | URL/token/kind → `/message` | 优先级/本地化短标题、HTTP 2xx 成功、10s | channels::gotify → config | gotify-notification, herdr-gotify-title | 高 | 内容与 priority；凭据及错误不泄漏 |
| N07 | notifiers/desktop.js / focus.js | 桌面 payload/点击 → WPF、toast、balloon、native | Windows 原生 Win32 桌面卡片（v2.21 起）定位与回焦，WSL 转 Windows，macOS Tauri stdout 或 osascript，原生 Linux 不支持 | channels::desktop → platform | macos-native-notification, wsl-desktop-notification, V10 | 高 | 真机权限、卡片/系统提示、点击回焦与平台 fallback |
| N08 | notifiers/sound.js | TTS/custom path → 播放结果 | Windows 原生 SAPI/Beep/MCI（v2.21 起）、WSL PowerShell、macOS say/afplay，beep fallback、自定义文件读 | channels::sound → platform | sound-mac, V10 | 中 | 错误回退和平台禁用、WSL 路径转换 |
| N09 | summary.js | 发送可见上下文 → 结构化摘要/失败 | 可关闭，不成为引擎依赖；OpenAI/Anthropic/Google/Qwen/DeepSeek JSON/SSE，请求和 token 限额 | channels::summary → config | summary-test-cli, engine-summary-diagnostics, summary-ui-copy | 高 | 禁用/失败仍送；桌面/声立即执行 |
| N10 | engine.js / state.js / claims | 多渠道/多个候选 → 聚合结果 | allSettled；任一渠道成功提交 claim；全失败 Codex 回滚或交给等待者；非 claim 通用 fingerprint 可能保留 | core + channels/store | codex-engine-claim, notification-delivery-recovery, I-DELIVERY | 高 | 一慢一快并发、部分成功、全部失败、进程崩溃 |
| N11 | 根脚本 / notifiers/feishu.js | 旧 Feishu ENV 与独立格式、穿戴设备经现有渠道 | 保留旧发送包装；穿戴由手机已有消息转发 | cli/channels → config | V05, V10 | 中 | 独立入口和目标显示确认 |

## 桌面与发行

| ID | 原始模块 | 功能与输入 → 输出 | 业务规则 | Rust 模块及依赖 | 对应测试 | 优先级 | 验收标准 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| D01 | App / Sidebar / QuickStartCard | 首页/导航、首次引导、配置缺失→页面 | 引导可关闭并 localStorage；环境状态/示例与打开目录 | desktop → ipc/config | deepseek-ui, about-project-ui, V11 | 中 | 首次、重新打开、缺 ENV、导航可达 |
| D02 | ChannelsPanel / SourcesPanel / SoundPanel | 六渠道、八主来源和声音设置 → config | 全局开关、独立阈值/路由、Claude onlyInteractive、声音自选及测试 | desktop → ipc/channels | channel-layout, claude-sdk-session-filter, deepseek-ui, V11 | 高 | 每开关 reload 等值，真实侧送达 |
| D03 | WatchPanel / useWatch | 启停、轮询配置、状态、最新日志/清空 → 界面 | 运行时 stdout、stderr、500 条显示 cap、磁盘日志与隐藏模式 | desktop → ipc/watch | cli-open-watch-log, V11 | 高 | 启停、杀进程、半行、触发及日志打开 |
| D04 | HooksPanel / useHooks | 九种集成的维护/预览（Herdr 独立）→ 状态 | 分步安装指引，deepseek macOS mount、手工复制命令、注册保护、打开插件文件 | desktop → ipc/sources | deepseek-ui, deepseek-desktop, V04/V11 | 高 | 预览/复制/错误文案、状态刷新和保留配置 |
| D05 | ThirdPartyPanel | Herdr 探测、配置/重连、链接/阈值/各通道 | 状态刷新独立，有效安装后启用；保留第三方配置 | desktop → ipc/sources | herdr-hook-install, V11 | 中 | 无软件/服务器、已启用、断桥、重连 |
| D06 | SummaryPanel / TestPanel | 摘要 provider/设置及测试；直接通知/Telegram check → 回显 | 按 UI 选择保存，脱敏诊断与 native marker 过滤 | desktop → ipc/channels | summary-ui-copy, summary-test-cli, macos-native-notification, V11 | 中 | 成功、失败和送达预览 |
| D07 | AdvancedPanel / App / Tauri lib | 系统设置与生命周期 | 登陆自启、静默启动、关闭 ask/tray/exit、Show/Quit、单实例唤醒、macOS Dock 快捷切换 | desktop → ipc/platform | tray-hide-source, macos-dock-hide, V10/V11 | 高 | 真机生命周期、托盘能恢复、权限和退出码 |
| D08 | ThemeSelector / i18n / CSS | 中英、亮/暗/系统、布局 → 展现 | 与系统偏好同步、持久化主题，列内容不溢出 | desktop | theme, channel-layout, V11 | 中 | 两语言、三模式、尺寸与重启保持 |
| D09 | AboutProjectPanel / useUpdateCheck | 版本、上游/发布链接、联系人和赞赏 → 信息 | 稳定版本比较、无自动升级；本地二维码、GitHub 外链 | desktop | about-project-ui, update-check, update-ui fixture | 中 | latest、no update、失败、URL 约束 |
| D10 | src-tauri/build.rs / tauri*.conf.json / tools | dev、UI build、portable、installer、mac app/DMG → 包 | Sidecar 绑定、Windows currentUser、macOS 架构和 Node 资源、构建环境交接 | desktop/cli/platform | tauri-build-env, macos-native-notification, V12 | 高 | 可安装可回退，原 Hook 与配置可继续用 |

子目录文本、测试入口与其映射索引见 [原始文件清单](source-inventory.md) 和[测试基线](test-baseline.md)。
