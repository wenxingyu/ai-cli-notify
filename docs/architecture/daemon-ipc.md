# Daemon 与 IPC

`ai-reminder daemon` 以数据目录为 profile。现有 `start` 和 `stop` 仍用于任务计时。Daemon 与 Standalone 通过 Source Adapter 获取生命周期证据，使用 `notify-core::Session` 生成通知，再由 `notify-channels` 应用渠道策略和跨进程 Claim。`notify-ipc` 只依赖传输和 JSON 类型。

## CLI 与用户服务

```text
ai-reminder daemon start|stop|restart|status|health
ai-reminder daemon install|uninstall
ai-reminder daemon autostart [status|on|off]
ai-reminder daemon reload-config|watch-status
ai-reminder daemon test-notification --source claude --title "Local test"
ai-reminder daemon status --event-id <id>
```

前台 `daemon serve` 供服务管理器使用。重复 `start` 返回正在运行的实例。`stop` 最多等待 8 秒观察单实例锁释放。仍在投递时返回 `stopping: true` 并退出 1。`health` 检查可达性和数据库读取，不可达时退出 1。生命周期命令使用 JSON 输出。

| 平台 | 启动与卸载 |
| --- | --- |
| Windows | Task Scheduler 使用当前用户 SID、InteractiveToken、最小权限和登录触发。卸载停止当前 profile 并删除对应任务。 |
| macOS | 用户 LaunchAgent 存于 `~/Library/LaunchAgents`，由 `launchctl` 的 `gui/<uid>` 域管理。卸载先 bootout 再删文件。 |
| Linux | systemd 用户单元存于 `$XDG_CONFIG_HOME/systemd/user` 或 `~/.config/systemd/user`。卸载先 `disable --now`，再移除该单元并重载。 |

服务名从 profile 路径派生，操作前检查已有条目的归属。重新安装会更新本应用的条目。卸载保留设置、日志和队列。服务按启动时的工作目录、用户环境与原配置优先级读取 `.env`。服务管理器通常无法继承交互式 Shell 的临时变量。

## 传输与权限

Windows 使用本地 Named Pipe。名称包含当前用户 SID 和规范化数据目录的 SHA-256 前缀。服务端用当前 SID 的受保护 DACL 创建管道，拒绝远程管道客户端。客户端核对服务端进程 SID，限制对端模拟权限为身份查询。读写使用带截止时间的 overlapped I/O。 [Windows overlapped pipe I/O](https://learn.microsoft.com/en-us/windows/win32/ipc/synchronous-and-overlapped-input-and-output)

macOS/Linux 使用 `/tmp/ai-reminder-<uid>/<profile-hash>.sock`。父目录由有效 UID 持有，组和其他用户无访问权限。持有实例锁后，只有旧端点属于当前用户且连接返回拒绝时才清理。正常退出仅清理本实例创建的 Socket。后台进程通过 `setsid` 脱离调用终端。

单实例锁随进程退出由内核释放。私有目录位于 `<data-dir>/daemon`，Unix 用 `0700`，Windows 用当前 SID 的受保护 ACL。启动验证目录权限，拒绝符号链接和 Windows 重解析点。旧 `app.host/port` 保留配置兼容性。

## v1 帧与请求

4 字节无符号大端长度前缀加 UTF-8 JSON，正文上限 1 MiB。单连接按顺序发送请求，每个响应对应一个 `request_id`。先通过 `Hello` 协商，再在连接空闲期限内复用。服务端每轮读写共享 2 秒截止时间，使用 8 个连接处理器和 8 个待处理连接槽。

```json
{"protocol_version":{"major":1,"minor":0},"request_id":"init-1","command":"Hello","payload":{"min_minor":0}}
```

```json
{"protocol_version":{"major":1,"minor":0},"request_id":"init-1","success":true,"error":null,"payload":{"version":{"major":1,"minor":0},"capabilities":["Notify","RegisterSession","UnregisterSession","WatchStatus","GetStatus","TestNotification","ReloadConfig","Shutdown","TakeDesktopNotifications"],"max_frame":1048576}}
```

主版本或最低 minor 超过支持范围时返回 `VERSION_MISMATCH`。客户端按回应版本发送后续请求。错误结构为 `{"code":"UNKNOWN_COMMAND","message":"unknown daemon command","retryable":false}`。其他错误包括 `HANDSHAKE_REQUIRED`、`INVALID_REQUEST`、`CONFLICT`、`BACKPRESSURE`、`UNAVAILABLE` 和 `INTERNAL`。服务端关闭截断、超长和过期帧。可恢复错误使用原请求和原事件 ID 重发。协议未提供读取配置密钥、打开任意路径或执行命令的接口。

| 命令 | Payload 与行为 |
| --- | --- |
| `Notify` | `event` 为 Source/Watch 已归一化的 Core Event，可带 `force`、`skip_dedupe`、`ready_at`。返回 `status`、`event_id`、`persisted`。 |
| `RegisterSession` | `session_id`、可选 `watch` 以及 `lease_ms`。相同 ID 更新租约，Watch 只接受 Claude、Codex、Gemini 的已知根。 |
| `UnregisterSession` | `{"session_id":"…"}`，返回 `removed`。 |
| `WatchStatus` | 返回租约数、来源、逻辑根数量和原生后端状态。 |
| `GetStatus` | 返回 PID、启动时间、uptime、队列深度、配置 revision 和 Watch 状态。可传 `event_id` 查询持久化与处理结果。 |
| `TestNotification` | 可带 `source`、`title`，通过本地通知配置投递并返回持久化回执。重试沿用 request ID。 |
| `ReloadConfig` | 重读设置和 `.env`。配置损坏时保留最后一次有效快照。 |
| `Shutdown` | 拒绝新任务并返回 `stopping`。等待正在投递的任务，尚未运行的已持久化任务由下次启动恢复。 |
| `TakeDesktopNotifications` | `{"session_id":"…"}`，返回并取走该 GUI 租约的 `notices`，每条包含 `title` 与 `body`。 |

P2 `hello`、`event.ingest` 及原 camelCase 信封继续可用，旧事件 ID 从归一化 Source Event 内容派生。

## Hook 回执与恢复

连接、协商和请求共享 450 ms IPC 预算。`accepted` 表示 SQLite WAL 已以 `synchronous=FULL` 提交。`duplicate` 表示相同 ID 和内容已入队。相同 ID 配上不同内容返回 `CONFLICT`。最终处理结果经 `GetStatus` 查询，和入队 ACK 独立。Codex、Gemini 等来源保留原生 Hook stdout 格式。

`daemon.mode: "standalone"` 关闭自动接入，默认尝试已运行的 Daemon。`daemon.standaloneFallback` 默认开启。发送前发现端点缺失或版本不兼容时走 Standalone。发送后回执不确定时，将同一 Job 持久化，再由本地处理器或 Daemon 竞争同一分片进程锁。关闭 fallback 时，连接失败的事件留待服务恢复。权限校验失败直接报错。兼容 `notify-hook` 在同目录发现工作区 CLI 且 profile 配置已启用或曾启动 Daemon 时，使用工作区 CLI 的 P5 路径。

待处理队列上限 4096，另保留 64 个本地补录槽。磁盘错误或上限耗尽时返回明确错误。已处理 ID 和脱敏结果保留 24 小时。Source 通知延时存入队列以便 Hook 尽快退出。重启恢复未处理任务，跨 Hook/Watch 继续使用 P4 指纹。远端接收和本地提交之间仍存在崩溃窗口，能否避免重发取决于 P4 Claim 和对端支持。显式跳过去重时，崩溃后的恢复重放可能重复发送。投递内部错误会按 `attempts` 做 1 秒到 32 秒的退避重试，并以 JSON 行写入 `daemon.log`（`delivery_retry` / `delivery_complete` / `invalid_stored_event`），仅包含 `event_id`、计数与错误类别，不记录 URL 或凭据。

## 统一 Watch

每个 profile 管理一套 P3 原生后端，按租约合并来源，根目录来自服务自身的配置。冲突的静默期取较长值，对账间隔取较短值。`daemon.watchSources` 可配置常驻来源，例如 `"claude,gemini"` 或 `"all"`。后台租约默认 5 分钟。前台 `watch` 每 3 秒续约，12 秒未续则过期。CLI 在 Daemon 可用时切换为注册模式，服务退出后恢复本地 Watch。重启从配置恢复固定来源，前台客户端重新登记租约。Watch 发出的通知也进入持久化队列。配置重载仅在有效 Watch 参数变化时重配置后端。

Daemon 协议暂未包括日志订阅、配置 patch 和 Hook 管理。现有本地 `config`、`hooks` 和日志命令继续有效。

P6 增加 macOS 桌面通知租约。客户端用独立的 `RegisterSession` 请求，参数含 `native_desktop: true`。持有该租约的 GUI 用 `TakeDesktopNotifications` 和自身 `session_id` 拉取至多 32 条有界通知；无有效租约且队列无法接收时走平台系统通知。队列交接表示已交给桌面程序，系统提示是否合法仍取决于系统权限。配置和 Hook 命令在 Tauri 后端直接复用 Rust 模块。 [桌面集成](desktop-integration.md)
