# P1 当前实现

[总体架构](overview.md)描述各阶段目标。本页记录当前 Workspace 的依赖和运行路径。

## Crate 依赖

```mermaid
flowchart TD
    cli[notify-cli / ai-reminder] --> config[notify-config]
    cli --> core[notify-core]
    cli --> types[notify-types]
    cli --> state[notify-state]
    cli --> sources[notify-sources]
    state --> types
    config --> storage[notify-storage]
    state --> storage
    core --> types
```

`notify-types` 定义事件和通知 DTO。`notify-core` 按归一事件评估通知候选并计算通用阈值决策。`notify-state` 管理旧任务计时、成功账本和跨进程 Claim，不持久化 Session 状态机。`notify-config` 读取兼容 JSON、dotenv 与原默认值。`notify-storage` 提供文件锁、有限读取和原子替换。`notify-cli` 连接 Source、基础渠道和命令输出。

## 事件与状态

事件编码包含 `event_id`、`source`、`session_id`、`turn_id`、`parent_session_id`、`cwd`、UTC 毫秒 `timestamp`、`event_type` 和 `payload`。事件和 Task 支持扩展字段。父 Session 可以来自 Fork，Source 必须另提供子 Agent 角色证据才能抑制子任务事件。

Core 只接受显式生命周期信号。活动记录更新时间。工具和子 Agent 以 ID 追踪。待确认与传输 ACK 都保留等待，匹配请求的 resolved 事件才清除。完成候选可在有未完成活动时暂存，待门槛清空后提交一次。故障、取消、关闭有独立的状态。Session 使用来源与 Session ID 隔离，拒绝退休 Turn 的旧事件。

运行时各入口（CLI Hook、Standalone Watch、Daemon 与桌面测试）对每条归一事件创建独立的 `Session::default()` 评估通知候选，再统一成 `Notification` 并通过共享 Claim 投递。跨事件生命周期与计时由 Source adapter 的专用 timing 文件以及 `notify_sources::WatchSessions` 维护；`notify-core::Engine` 保留为纯内存状态机与基准，不接入持久化。`state.json` 继续保存旧任务计时（`start`/`stop` 兼容）与未知扩展字段；成功账本与跨进程 Claim 使用 `state.sqlite3`。原始 Source 的专用字段和计时格式继续由 P2 Adapter 管理。

## 配置与持久化

配置保留旧文件名、默认、ENV 优先级、BOM 和已知迁移规则。`config --set` 对已知顶层子对象沿用浅 patch，保留尚不认识的扩展字段。`config --migrate` 在旧设置备份后落盘版本 2。已损坏设置读取时使用默认值并在 stderr 提示，写入保留损坏文件并返回错误。`Settings::ui()`、`daemon()` 以及各渠道 `webhook()`/`telegram()`/`email()`/`gotify()`/`desktop()`/`sound()`/`summary()` 提供带默认与旧值 coercion 的强类型视图，原始 JSON 仍用于扩展字段透传与补丁。

`state.sqlite3` 使用 SQLite WAL 与 `synchronous=FULL` 保存成功去重账本和迁移元数据；首次访问时从旧 `state.json` 的 `recentNotifications` 一次性导入（主文件损坏时回退 `.bak` 并归档损坏副本），未导入前不写新账本。旧 `state.json` 继续服务 `start`/`stop` 任务计时，沿用进程间文件锁、备份、损坏恢复和未知字段保留；普通通知投递不再重写该文件。指纹锁覆盖重复检查和发送（固定 4096 个分片，避免锁文件无限增长），通知成功才在 SQLite 中提交账本。所有渠道失败、异常或持有进程退出均释放锁。过期清理在申请和显式清理时执行。指纹归一使用 `notify-types::fingerprint_key`，与 legacy ingress 共享同一算法。

远端已送达和本地提交之间存在结果未知窗口。后续联合持久化与下游幂等见 [通知设计](notification.md) 和 [Daemon IPC](daemon-ipc.md)。

## CLI 边界

`ai-reminder` 提供 Clap 命令和 P0 已记录的别名。JSON 响应和原生 Hook stdout 分开处理，诊断走 stderr。主机 Hook 超过 stdin 限制时仍保留该 Source 的应答契约。独立模式使用 Rust Config、Core、State 与渠道，`--daemon-endpoint` 重用 P2 IPC 客户端。

P1 Watch 使用定时扫描、JSONL 字节游标、Codex 增长文件再附加与 Gemini 快照。日志落盘并通过 stderr 提供诊断。系统事件订阅、文件身份、Codex SQLite/WAL 和 TUI 后端由后续 Watch 阶段实现。

基础渠道独立于 Core。桌面与声音可先发送，网络渠道沿用 P0 的摘要成功优先与失败后原文降级，相关 HTTP 请求按设置超时。通道完整格式、复杂平台交互和真实服务验证见 [P1 验收报告](../migration/P1-acceptance-report.md)。
