# 原协议兼容矩阵

来源为本地 v2.20.0 提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`。旧 CLI 的 JS 内部返回对象与进程 stdout 分开记录。状态与结果字段按实际 producer 维护，UI TypeScript 只描述自己消费的子集。

## 配置 JSON

机器可读结构见 [settings.schema.json](settings.schema.json)，逐字段值见 [settings-defaults.json](../../tests/fixtures/config/settings-defaults.json)。Schema 是 P0 从默认对象和消费方重建的结构参考。旧 loader 不做严格类型校验，未知键和值型异常需遵循差分 oracle；不得用该 schema 拒绝旧设置。根目录 `config.example.json` 是 legacy 示例，不代表 v2 schema。

| 项 | 默认或规则 | 源 |
| --- | --- | --- |
| `version/app/format` | `2`、`127.0.0.1:3210`、`includeSourcePrefixInTitle:true`。engine 当前构建标题时直接传 true；未发现 host/port 启动监听 | `default-config.js; engine.js` |
| `ui` | zh-CN；ask 关闭；autostart/silentStart/hideDockIcon/autoFocusOnNotify/forceMaximizeOnFocus/confirmAlert.enabled 为 false；showUserGuide 为 true；focusTarget auto、保留 Watch 日志 7 天、notificationMode hooks。确认启用时，Codex 使用显式输入工具；关键词与问号检测在当前实现禁用 | `default-config.js; watch.js; App.tsx` |
| `summary` | false、openai、空 URL/key/model/prompt、30 s、200 tokens；provider 支持 openai、anthropic、google（gemini 别名）、qwen、deepseek，后两者走 OpenAI 兼容请求。允许自定义 endpoint、JSON 与 SSE。运行时将 1200/15000 ms 都换为 30000 ms；设置文件迁移只重写 15000 | `summary.js` |
| `channels` | webhook/telegram/sound/desktop 全局开，email/gotify 关。Webhook URL 空、Feishu 卡关、摘要成功附原文关、普通输出 3000、模板空。SMTP 465/TLS；Gotify priority 5/8/10；desktop 3000 ms；sound TTS+beep fallback/custom off；Telegram 代理字段支持候选名称列表 | `default-config.js; notifiers/*` |
| `sources.*` | Claude/Codex/Gemini/OpenCode/Grok/Antigravity 开；Herdr/ZCode/DeepSeek 关。均阈值 0，webhookUrls []，per-source webhook/desktop/sound 开、email/telegram/gotify 关。Claude onlyInteractive true | `default-config.js` |

### 加载、保存与历史迁移

- `settings.json` 优先。UTF-8（可有 BOM）、UTF-16 LE/BE BOM。当前文件存在但无法读取/解析时回默认；文件缺失才尝试项目根 `config.json`。读取不会写回迁移。
- 版本严格数值 `2` 时对象深合并，数组整体替换并保留未知键。`config --set` 首先浅合并顶层，再 normalize/save；因此部分嵌套 patch 可将其他兄弟键恢复到默认。写 UTF-8，两空格 JSON。
- legacy `app.name/version/description` 与 `notification.{feishu,telegram,sound}.enabled` 迁入，enabled 支持布尔或字符串 true/false。旧 `notification.feishu.webhook_url` 成为通用 URLs，旧 enabled 进入 Claude 路由。v2 `channels.feishu` 的开关仅在尚无 webhook section 时继承，其 URL 在通用数组空时填入。`sources.*.channels.feishu` 写入对应 webhook 开关。`Number(summary.timeoutMs)===15000` 升为 30000，其它值保留。
- 仅显式 JSON 布尔量覆盖 `NOTIFICATION_ENABLED/SOUND_ENABLED` 的兼容行为；前者覆盖未显式设值的 global webhook/telegram/email/gotify，后者仅覆盖 sound。Tauri Rust 启动时直接读设置，编码/路径 fallback 与 Node 有差异。

### ENV

| 键 | 解析、优先级或用途 |
| --- | --- |
| `AI_CLI_COMPLETE_NOTIFY_{DATA_DIR,ENV_PATH}`、`AICLI_COMPLETE_NOTIFY_{DATA_DIR,ENV_PATH}`、`TASKPULSE_{DATA_DIR,ENV_PATH}`、`AI_REMINDER_{DATA_DIR,ENV_PATH}` | 各取首个 override。ENV 路径指定且被选中时 dotenv 覆盖进程环境。其他情况继承变量优先，仅加载首个存在文件 |
| `AI_CLI_COMPLETE_NOTIFY_PACKAGED` | `1` 强制 packaged 检测；也识别 process.pkg/macOS Resources 可执行路径 |
| `APPDATA/USERPROFILE/HOME` | 用户目录定位；Node 用 os.homedir，Tauri 自己读 |
| `NOTIFICATION_ENABLED/SOUND_ENABLED` | 兼容开关 true/false，详见加载规则 |
| `WEBHOOK_URLS`、`{CLAUDE,CODEX,GEMINI,OPENCODE,ZCODE,DEEPSEEK,GROK,ANTIGRAVITY}_WEBHOOK_URLS` | Source ENV > Source JSON > global ENV > global JSON，同目标去重；Herdr 只支持 JSON 路由与通用 ENV |
| `WEBHOOK_USE_FEISHU_CARD/WEBHOOK_FORMAT/WEBHOOK_INCLUDE_OUTPUT_WHEN_SUMMARY/WEBHOOK_OUTPUT_MAX_LENGTH` | ENV 优先，`WEBHOOK_FORMAT` 提供旧 card 模式 fallback；各 `*Env` 设置字段可改名 |
| `FEISHU_GROK_LOGO_KEY/FEISHU_ANTIGRAVITY_LOGO_KEY/FEISHU_WEBHOOK_URL` | 前两项覆盖卡片图标；最后一项为旧飞书模块的 ENV 名 |
| `TELEGRAM_BOT_TOKEN/TELEGRAM_CHAT_ID/HTTPS_PROXY/HTTP_PROXY/https_proxy/http_proxy` | 令牌与 chat ENV 优先，可改键名；代理候选中第一个非空 ENV 优先于 proxyUrl |
| `EMAIL_HOST/EMAIL_PORT/EMAIL_SECURE/EMAIL_USER/EMAIL_PASS/EMAIL_FROM/EMAIL_TO` | 非空 ENV 优先，可改名。缺失 from 时可回落 user |
| `GOTIFY_URL/GOTIFY_APP_TOKEN` | ENV > JSON，可改名 |
| `SUMMARY_ENABLED/SUMMARY_PROVIDER/SUMMARY_API_URL/SUMMARY_API_KEY/SUMMARY_MODEL/SUMMARY_TIMEOUT_MS/SUMMARY_MAX_TOKENS/SUMMARY_PROMPT` | 摘要覆盖，provider 还可从 URL 推断 |
| `NOTIFICATION_DEDUPE_MS` | 默认 120000，最小 30000；`HOOK_STDIN_TIMEOUT_MS` 缺省 1500；`CLAUDE_HOOK_NOTIFY_DELAY_MS` 控制 Stop 延迟，正常完成默认 1200，错误路径立即 |
| `CODEX_HOME/CODEX_TUI_LOG_PATH/CODEX_WATCH_BACKEND` | Codex Hook 配置根、TUI log 覆盖、Watch 后端选择。文件发现路径详见下表 |
| `CODEX_TOKEN_GRACE_MS/CODEX_STRICT_FINAL_ANSWER/CODEX_FINAL_ANSWER_QUIET_MS/CODEX_EMPTY_PHASE_QUIET_MS/CODEX_FOLLOW_TOP_N/CODEX_SEED_CATCHUP_MS` | Session 模式依次默认 1500/1/800/15000/5/30000；各数值有源码下限 |
| `CODEX_SQLITE_TAIL_BYTES/CODEX_SQLITE_MAX_SEEN` | SQLite/WAL 尾部默认 4 MiB，记录集合默认 4000，最小 512 KiB/1000 |
| `OPENCODE_CONFIG_DIR/GROK_HOME/ZCODE_CONFIG_DIR/HERDR_CONFIG_DIR/HERDR_BIN_PATH/DSH_HOME` | 对应配置、插件、可执行文件发现覆盖 |
| `GROK_HOOK_EVENT/ZCODE_SESSION_ID/ZCODE_PROJECT_DIR/CLAUDE_SESSION_ID/CLAUDE_PROJECT_DIR` | Grok→Claude 共存抑制需匹配 Grok stop/安装状态；ZCode 计时和 cwd 的部署兼容 |
| `AI_CLI_COMPLETE_NOTIFY_DESKTOP_STDOUT/DESKTOP_NOTIFY_MODE/WSL_DISTRO_NAME/WSL_INTEROP` | 原生桌面桥（`1` 启用）、Windows backend 强制 `popup/balloon/toast`、WSL 探测 |
| `TERM_PROGRAM/VSCODE_PID/ComSpec/PATH` | 工作区定位、Windows 子命令 fallback、Herdr/平台命令搜索 |
| `AI_REMINDER_PATH`、`AI_NOTIFY_SIDECAR_{PLATFORM,ARCH}` | Herdr 写入第三方配置的桥路径；后两项用于打包工具 |

隐式 dotenv 顺序通常为 exe 旁、cwd、数据目录、项目根。macOS packaged 为数据目录、cwd、exe 旁、项目根。没找到现有文件时 dotenv 仍可尝试默认 cwd。`env-status` 有独立探测逻辑，推荐路径随打包/显式路径变化。

`.env.example` 仍列 `CODEX_COMPLETION_ONLY`（模板注释），当前 runtime 没有读取该变量。模板展示 `CODEX_EMPTY_PHASE_QUIET_MS=120000` 作为示例，运行默认 15000。README 写有 Claude 60/15 秒自适应说明，实际 Claude Watch 使用一个 `quietMs`，工具状态通过停止定时器处理。未指定 `--claude-quiet-ms` 时，启动器传入的 Gemini quiet 也可成为 Claude 的 fallback，因此 CLI 缺省得到 3000 ms，React 启动时显式传 60000 ms。

## 数据目录与文件

| 文件 | 约定 |
| --- | --- |
| 数据根 | override 用 Node path.resolve，其后 APPDATA/ai-cli-complete-notify，再 ~/.ai-cli-complete-notify。Tauri 保留原始相对 override，使用 USERPROFILE/HOME 回退 |
| `settings.json/.env/.env.example/state.json` | 设置、敏感 ENV、引导样例、任务/去重状态。`state.json` 为 `{tasks:{"source::cwd":{source,cwd,task,startedAt}},recentNotifications:[{fingerprint,timestamp,attemptToken?}]}`；v2.21 去重账本迁移到 `state.sqlite3` 后旧文件保留任务计时与原始内容兼容。 |
| `watch-logs/watch-YYYY-MM-DD.log` | 本地日期。按日期文件名查找 latest，文件 mtime 执行启动时清理 |
| 数据目录的 `{codex,zcode,grok,antigravity}-timing/*.json` | 各 adapter 键与一次 Stop 时长冻结/匹配 |
| `{codex,deepseek,grok,antigravity}-notification-claims/<hash>/` | 进程间所有权记录和成功标记；见 `codex-notification-claim.js` |
| Hook 提醒状态 | `.hook-reminder-state.json` 记录提示进度，按 Source 实施 24h 冷却 |
| Claude Watch | `~/.claude/projects/**/*.jsonl` |
| Codex Watch | `~/.codex/sessions/**/*.jsonl`，默认 `~/.codex/log/codex-tui.log`，另读 `~/.codex/logs*.sqlite` 和对应 WAL；Hook 用 CODEX_HOME |
| Gemini Watch | `~/.gemini/tmp/**/chats/**/session-*.json` snapshot，按路径、mtime、messages 长度跟踪 |

## CLI 参数与进程输出

`args.js` 仅识别双横线，支持 `--k v`, `--k=v`, `--k`，空值或下一个 token 为双横线置 true；重复最后覆盖，`--` 后为子进程 argv。`--s/--m/--t/--p/--h` 是长键别名，单横线进入 positional。布尔 flag 多用 JS truthiness，`--flag=false` 是真值字符串。未列出的 flag 多被忽略。无命令、help、--help、--h 输出中文用法，0。

| 命令 | 参数与 stdout | stderr 与退出 |
| --- | --- | --- |
| `start` | `--source/--s` 默认 claude，`--task/--message/--m` 默认任务已完成；输出 `已记录开始: <source> (<cwd>)` | 0；异常入口输出 `运行失败: ...`，1 |
| `stop` | 同 start + `--force`；取计时后打印 `已跳过提醒: <reason>` 或每渠道 `OK/FAIL <channel>[: <error>]` | 渠道失败仍 0；CLI 异常 1 |
| `notify` | 同 stop + `--duration-minutes/--duration-ms`（前者优先）、`--from-hook`、`--skip-dedupe`；Antigravity `--antigravity-event start/stop`；普通文本同 stop | Hook stdout 变体见下表，CLI 异常 1 |
| `run` | 同 stop + `-- <command> [args...]` 或其 positional；继承子进程 stdio；自动文本为完成/失败与 120 字符预览 | 退出码从子进程继承；缺命令 1，非 Windows spawn 错通常 127，Windows 尝试 ComSpec |
| `watch` | `--sources/--source/--s` 默认 all，仅启动 Claude/Codex/Gemini，逗号分隔；`--interval-ms` 1000、`--gemini-quiet-ms` 3000、`--claude-quiet-ms` 缺省走源码默认；`--quiet` 关闭主要控制台日志仍写盘 | SIGINT/SIGTERM 清理后 0。stderr 供运行期诊断，UI 另标记 |
| `paths` | pretty JSON `{dataDir,envPath,settingsPath,statePath,watchLogsDir,activeWatchLogPath,latestWatchLogPath}`；无 latest 时空字符串 | 0；轻量路径无需 engine |
| `env-status` | `--create-example`；pretty JSON `{ok,status,dataDir,envPath,loadedEnvPath,envExists,examplePath,exampleExists,exampleCreated,error}`，loaded/missing | 根据 status.ok，错误 1 |
| `config` | 无 flag 读 normalized pretty JSON；`--set <JSON>` 写回并输出 JSON | JSON/写失败通用异常 1 |
| `open-file` | 位置参数或 `--path/--p`，`--text` 强制文本；stdout `{"ok":true}` | 缺路径 JSON 错误在 stderr，可另有通用失败行；路径不存在/启动失败 1 |
| `open-watch-log` | 有日志打开最新文本文件，否则打开数据目录；stdout `{ok:true,logReady:bool}` | 启动器错误 1。Windows 用 Notepad 打开文本，其它按平台 opener |
| `telegram-check` | pretty JSON `{ok,stage,tokenSource,chatIdSource,settingsTokenOverridden,proxyEnabled,botUsername?,error?}`，字段见[扩展结果](legacy-commands.md) | 检查失败 1；只读 getMe/getChat |
| `summary-test` | `--notify`、`--source/--s`；pretty JSON 成功 `{ok:true,summary,...}`，失败 `{ok:false,error,status?,detail?}`。启用 notify 时添 `notification:{skipped,reason,results:[{channel,ok,error?}]}` | 通知诊断转 stderr；摘要请求失败仍 0，异常 1 |
| `hooks` | 默认 status；install/uninstall/status/preview/mount，`--target/--t`，`--json` 见下表 | 非法 install/uninstall target 与未知子命令 1；preview 无效 target 回落 Claude |
| 未知命令 | 无正常 stdout | stderr `未知命令: ...`，1 |

额外根入口 `feishu-notify.js`、`telegram-notify.js`、`notify-sound.js`、`notify-system.js` 为旧独立包装；`setup-wizard.js`/`npm run wizard` 为交互配置入口。详细 argv、结果和打包脚本见[补充契约](legacy-commands.md)。

### Hook stdout 与管理结果

Hook 从 UTF-8 stdin 缓冲单值 JSON，默认最多等 1500 ms；空、解析失败或读错误返回 null，分支各自决定跳过。特殊 Hook 的 `console.log` 诊断转 stderr，以下约定也适用于跳过。

| Source | stdout |
| --- | --- |
| Gemini、Codex、DeepSeek | 单行 `{}` |
| Antigravity | stop 单行 `{"decision":"allow"}`，start/其它 `{}` |
| Grok、ZCode | 空 |
| Claude、OpenCode、Herdr | 普通通知文本（部分早返回不输出） |

Codex、DeepSeek、Grok、Antigravity 强制关闭桌面 stdout 桥，ZCode/Gemini 诊断重定向。Codex/DeepSeek/Grok/Antigravity/ZCode 不接受 Hook `--force` 绕过计时阈值。直接 notify 不受该限制。

- `hooks status` 默认输出九个 key，Herdr 为 `{supported:true}`；显式 herdr/grok/antigravity 仅返回该 key。通用 `{installed,settingsPath}`，ZCode 加 `hooksEnabled`。Herdr 另带 `enabled,configured,herdrBin,dependencies:{bash,python3},available,error,plugin`。DeepSeek 另带 `pluginDir,requiresManualInstall,installCommand,removeCommand,instructions,desktop`，Desktop 有 `available,registered,activation` 等探测字段。
- `install --json` stdout 紧凑 `{ok,step?,errorCode?,error?}`，目前仅 Antigravity 透出 error；文本成功含路径与需要的信任/重载/手动提示。失败分支可能另有总入口的 stderr。
- 卸载只对 DeepSeek/Antigravity 的 `--json` 返回 `{ok,errorCode?,error?}`；其它保持文本。`mount --target deepseek` 固定 JSON，返回操作 `ok` 与 step/errorCode/error 等条件字段，失败 1。
- `preview` 返回 JSON 文本、OpenCode ESM 源码、Herdr 指引或 DeepSeek 手工命令，读取无写入。插件与 Hook 形状见下表。

### Hook 配置形状与迁移

| Source | 文件/形状 | 安装、识别、移除 |
| --- | --- | --- |
| Claude | `~/.claude/settings.json`，`hooks.Stop[].hooks[]` command | 将 legacy flat hooks 按 event/matcher 转为嵌套；识别本工具 marker/兼容项，保留他人 Hook；旧 Stop force |
| Codex | `$CODEX_HOME/hooks.json` 或 `~/.codex/hooks.json`，`hooks.{UserPromptSubmit,Stop}[].hooks[]` command，Stop async true/timeout 120 | 两事件均检测。校验结构，非法 JSON 保留。仅移除自身 handler。安装后在 /hooks 审核信任，不代开 feature |
| Gemini | `~/.gemini/settings.json`，`hooks.AfterAgent[].hooks[]` command | 从 legacy flat migrate，移除自有旧条目，保留其它 hook；status 仅认嵌套 |
| OpenCode | `$OPENCODE_CONFIG_DIR/plugins/ai-cli-complete-notify.js` 或 `~/.config/opencode/...` | 生成 ESM，使用 marker 判定所有权。预览给出完整模块，卸载删除自有文件 |
| Herdr | 插件 `8liang/herdr-ai-notify`，ID `8liang.herdr-ai-notify`。`plugin config-dir` 下 `config.env` 和 `ai-cli-complete-notify-bridge` | 安装或复用插件→合并 AI_REMINDER_PATH→enable。显式检查依赖、启用、bridge freshness。卸载用插件命令。保留用户其它 ENV |
| ZCode | `$ZCODE_CONFIG_DIR/config.json` 或 `~/.zcode/cli/config.json`，`hooks:{enabled:true,events:{UserPromptSubmit,Stop}}`，块内 `{type:"process",command,args}` | 不经 shell；替换自有项，保留其它事件和值。状态单独报告 enabled；卸载收回自有 handler |
| DeepSeek | 数据目录 `deepseek-plugin` 中 `package.json/index.js/cordis.patch.yml`，官方 ESM observer；Harness profile 本地安装 | 受所有权、链接与 Desktop 注册检查约束。macOS Desktop 关闭后 mount 调用 dsh 并验证注册，其他手工。移除本地 bundle 不代卸 profile 注册 |
| Grok | `$GROK_HOME/hooks/ai-cli-complete-notify.json` 或 `~/.grok/...`；`x-ai-cli-complete-notify` checksum，嵌套 UserPromptSubmit/Stop command+argv，5/60s | 拒绝外来、损坏、改后标记不符、链接。安装后重载和用户信任 |
| Antigravity | `~/.gemini/config/hooks.json` 顶层 `ai-cli-complete-notify`，其中 PreInvocation/Stop command 5/60s | 原子更新自有命名块，保护外来/损坏配置，平台 quote；退出重开会话 |

### Watch 日志

磁盘每行 `[YYYY-MM-DD HH:mm:ss] <line>`，本地时间。stdout 出现启动 `watching sources=... intervalMs=... geminiQuietMs=... claudeQuietMs=...`、`[watch][source] following ...`、`[watch][codex] backend=...`、fork/goal/skip 等诊断、`[watch][confirm:source] ...` 及结果。结果串为 `sent: <ok>/<total>` 或 `skipped: <reason>`。部分失败附 ` errors: <channel>: <error>`，多错误用分号连接并脱敏；摘要可附 ` summary: used`、` summary: skipped` 或失败信息。UI 给每个显示行另加 `[HH:mm:ss]`，stderr 行另加 `[stderr]`。平台通知 marker 必须从可见日志过滤。

## 桌面 IPC

| 接口或事件 | 参数和响应 |
| --- | --- |
| `get_startup_status` | 无参数，`{autostartEnabled,autostartSupported,silentStartRequested,autostartError:null|string}` |
| `set_autostart_enabled` | `{enabled:boolean}`，返回实际 bool 或 String error |
| `hide_to_tray` | 无参数，成功 null/void；Tauri error string |
| `set_dock_hidden` | `{hidden:boolean}`，成功 null/void；macOS 交主线程，其它平台为空操作 |
| `app-close-requested` | 窗口 emit 单元 payload，React 打开确认框；tray/exit 由原生直接处理 |
| Shell sidecar | `binaries/ai-reminder` execute `{stdout,stderr,code}`（null code 映射 0）。spawn 使用 stdout/stderr data、child.kill；Watch UI 缓冲半行。CLI 由上表覆盖 |
| 通知桥 | stdout `__AI_CLI_COMPLETE_NOTIFY_DESKTOP__{"title":"...","body":"..."}`。Tauri notification 检查/请求权限，调用 sendNotification；其 UI 显示不视为已收到系统投递确认 |
| 插件与运行时 | shell.open 对外链接、dialog.open 选文件、process.exit、通知权限；single-instance callback 与 macOS Reopen 是原生事件。无自定义 daemon IPC |
| React DTO | `AppConfig/HookStatus/HookActionResult/WatchPayload/EnvSetupStatus` 定义在 `src-ui/lib/types.ts`。WatchPayload 为 `{sources,intervalMs,geminiQuietMs,claudeQuietMs}`；HookActionResult `{ok,output,errorCode?}`。更新检查单独请求 Releases |

Rust `notify-ipc` 是拟增的版本化本地接口。兼容收口见[桌面设计](../architecture/desktop-integration.md)。

## Source 数据契约

Hook 通过 stdin 传递实际客户端事件，安装片段只绑定进程。归一前保留字段和别名，不把 Claude、OpenCode、Herdr 的无专属上下文 fallback 改成严格拒绝，除非差分结果或 Review 确认变更。

| Source | 原始生产端数据及归一 |
| --- | --- |
| Claude | `Stop` 使用 `hook_event_name,last_assistant_message,transcript_path,cwd,task_info`。`entrypoint=sdk-cli` 或 `promptSource=sdk` 为 SDK，`cli/typed` 为 interactive，未知仍可送。前 64 KiB 找 origin、尾 256 KiB 找非 `isSidechain` 的助手文本。Watch `user/assistant` 顶层 `timestamp,cwd,message.content`，`tool_use` 和 `tool_result` 更新同一回合，文本 API 错误走 error 通知。 |
| Codex Hook | `UserPromptSubmit/Stop` 需要 `session_id,turn_id`，Stop 读 `transcript_path,last_assistant_message`。 transcript 匹配 task_started/task_complete/thread_goal_updated，过滤 `thread_source/source.subagent`。计时文件按 `sha256(JSON.stringify([sessionId,turnId]))` 命名，记录 `startedAt,stoppedAt?`。 |
| Codex Watch | JSONL `session_meta`、`turn_context`、`event_msg`、`response_item`。显式 `task_complete` 从 `last_agent_message,last_assistant_message,assistant_message,message,content,text` 找正文，配 `token_count` grace。final_answer 或空 phase quiet 是 fallback；处理 `request_user_input[_async]`、具体 call IDs 与后续回复。Fork 找 `forked_from_id/forkedFromId` 的父 transcript，原 session 的 `thread_settings_applied` 后等待新 user；父 turn 集合已知时允许第一条不属于父的 task_started/turn_context。 |
| Codex SQLite/TUI | SQLite 后端读取主文件/WAL 尾部字节并在 `SSE event: ` 后提取平衡 JSON；不执行 SQL。识别 `response.created/output_item.done/output_text.done/completed`、goal 更新、显式输入。首次是 seed，seen 有界。TUI tail 另做失败诊断，抑制可恢复后台 WARN。文件后端 auto 启动时先查 JSONL，再 SQLite。 |
| Gemini | Hook `AfterAgent`（旧 payload 无 event 但有 `prompt_response/output_content` 也可识别）、正文 `prompt_response/output_content/response/assistant_message`，用户 `prompt/user_message`。Watch JSON `{messages:[{type,timestamp,content/parts/text}]}`，type 为 user/gemini。Scope 优先 transcript/currentFile basename 小写，再 session ID；空正文无明确 key，明确 key 忽略 cwd。 |
| OpenCode | 生成 ESM `AiCliCompleteNotifyPlugin`，客户端 `session.status` 仅 idle，兼容 `session.idle/session.error`。`client.session.messages` 取可见助手文本，按 0/150/500 ms 等待重试。Bun.spawn 忽略输出；stdin `hook_source,hook_event_name,cwd,task_info,session_id,error_message,project_name,assistant_message,output_content`。本地事件键为 event、session、error；进程 engine 仍有去重。 |
| Herdr | 外部插件将 done/blocked 通过桥转为 `hook_source:'herdr-plugin'`、`session.idle/session.error` 与 cwd/error/output。默认关闭。Herdr 与原生 Source 的命名空间不同，使用两者可能各收到一条。 |
| ZCode | `UserPromptSubmit/Stop`；session_id/sessionId 和 cwd 可回退 ENV，内容从 response/output_content/assistant_message/last_assistant_message，缺内容用项目名。计时按 cwd/session hash，首次 Stop 冻结，明确 key 的正文范围要沿用 JS 指纹裁剪。 |
| DeepSeek | ESM observer 读取 `turn/start`、`user/message`、`assistant/message`、`turn/end`，跟踪直接用户来源，排除 subagent、goal/schedule 和活动目标。发送 `{hook_event_name:'TurnEnd',session_id,turn_id,cwd,started_at,completed_at,user_prompt,last_assistant_message,reason:'completed'}`，`turn_id` 为整数，时间为数字毫秒。 |
| Grok | `hookEventName/hook_event_name` 的 user_prompt_submit/stop 及 PascalCase；Stop 要求 `reason:'end_turn'`，subagentType 拒绝；sessionId/session_id、promptId、cwd 和 timestamp；正文 lastAssistantMessage/last_assistant_message。计时为每 Session 最新 prompt，明确 key 按 Session/Prompt hash。 |
| Antigravity | `PreInvocation` 对应 start，`invocationNum` 缺省/0 记录，保留 `initialNumSteps` 和 `lastUserInput` hash；Stop 要匹配 conversationId、prompt、`fullyIdle:true`、正常 termination reason 且无 error。正文 `finalModelOutput` 或尾读 `transcriptPath`（缺省回退 brain/conversation 路径），工作目录取 `workspacePaths` 的首个绝对路径。 |

通用 fingerprint 为 `source::cwd::text`，统一空白、小写，文本裁剪 240 UTF-16 code units，最近记录上限裁剪至 200。明确键忽略 cwd。Codex completion 使用独立 claim，DeepSeek/Grok/Antigravity 以 fingerprint 申请各自 claim。claim 目录用 SHA-256，pending owner 含 PID、随机 token，默认租约 180000 ms，50 ms 轮询。成功标记保留至 dedupe window，失败、死进程或过期可接管。对普通 fingerprint，Codex 用 attemptToken 定向撤销全失败记录，其他通用路径保留原失败形成的短窗口。
