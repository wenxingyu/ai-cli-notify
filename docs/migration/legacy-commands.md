# 独立脚本与扩展结果

| 入口 | 兼容输入 | 可见结果 |
| --- | --- | --- |
| `node feishu-notify.js` | `--webhook`、`--message/--task`，默认测试消息 | 通用 webhook provider 检测，输出中文成功/失败，渠道失败 0，异常 1 |
| `node telegram-notify.js` | `--message/--task`，默认测试消息 | 直接 Telegram，中文成功/失败及错误，渠道失败 0，异常 1 |
| `node notify-sound.js` | 无 CLI 参数，固定任务完成 | 直接播放，中文成功/失败，播放失败 0，异常 1 |
| `node notify-system.js` | `--source/--s`、`--message/--task`（message 优先），`--event start/stop` 或 `--start/--stop`，`--duration-minutes/--duration-ms`、`--force` | start/stop/直接发送，无主 CLI 的结果摘要，可有渠道自身日志，异常 1 |
| `npm run wizard` / `node setup-wizard.js` | readline 顺序询问 webhook、URL、Telegram 凭据、阈值和测试 | 更新 v2 settings.json 和数据目录 .env，保留其它 ENV 行，多源阈值统一，可打印发送结果 JSON，异常 1 |

`package.json` 发布元数据 2.20.0，CommonJS，无 `bin` 映射或 `test` script。已有 `dev/dev:ui/build:ui/tauri`，`build:sidecar` 及 win/mac、mac:x64、mac:arm64 别名，`dist/dist:portable/dist:installer/dist:mac/dist:mac:app/dist:mac:dmg`，以及 wizard。`build-tauri.bat` 为 Windows 构建包装。Windows 便携/installer 与 macOS app/DMG 使用独立打包流程，macOS 包内有 Node 与资源启动器，Windows 使用 pkg sidecar。README 介绍原始命令与部署，脚本以实际源码为 oracle。

## engine JS 返回值

`sendNotifications` 返回 `{skipped:boolean,reason:string|null,results:ChannelResult[],summary?:SummaryDiagnostics}`。结果顺序 desktop、sound、telegram、webhook、email、gotify。被抑制时为空列表，无 summary。channel result 包括 `channel,ok,error?` 和渠道扩展字段。Webhook 有 `results:[{url,provider,format,ok,status?,error?,response?}]`，SMTP 有 `messageId`。Desktop/Sound 可报告各自 backend 错误；Promise reject 统一为 `channel:"unknown"`。CLI 常规通知将这些内层对象格式化为文本。开发诊断结构中的 URL/raw response 需按外部接口做脱敏。

`summary` 诊断包括 `attempted,used,skipped?,reason?,status?,error?`。`summary-test` 输出 provider 汇总结果，`ok:true` 带 `summary,status`，失败含 `error,status?,detail?`。可选通知字段含 `skipped,reason,results[]`，每项 `channel?,ok,error?`；nested webhook 错误也折叠到 error。

`telegram-check` 进程 stdout 为 `{ok,stage,tokenSource,chatIdSource,settingsTokenOverridden,proxyEnabled,botUsername?,error?}`，`stage` 是 getMe/getChat。来源对象包含 `source`（env-file/process-environment/settings/missing）及可选 `envFile,shadowsEnvFile`。username 仅在 getMe 成功后出现。成功时 error 可为 null；不公开 Bot Token、chat ID 或原始响应。

## Desktop 扩展数据

`deepseek.desktop` 的运行对象包含 `available,registered,activation,profilePath,pluginDir`，探测成功另有 `appPath,dshPath`，失败可以带 `errorCode,error`。挂载额外 `ok`，成功返回安装/注册状态，失败按 `desktop_...` 分类，与本地 bundle 状态分别显示。`activation` 当前为 unknown。UI 保留错误到中英提示的映射。

`UpdateCheckResult` 含 `status(update-available/up-to-date/ahead),currentVersion,latestVersion,releaseUrl`，UI 另有 checking/error。GitHub latest API 10s，tag 必须是稳定三段版本（可有 v），只允许本仓库 Releases HTTPS URL。配置 save 使用 sidecar JSON，debounce 更新全设置 300 ms。主题、Quick Start 的已关闭状态另用 localStorage。
