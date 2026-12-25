# Rust 总体架构

AI CLI 或日志提供生命周期证据。Source Adapter 将证据转换成归一事件。纯内存 Core 按 Session/Turn 推进状态并产生通知候选。渠道层计算开关、时长、指纹和投递顺序。Standalone、Daemon 和 Tauri 共用上述 Rust 类型与逻辑。上游 v2.20.0 契约和迁移差异由矩阵维护。[P0 功能矩阵](../migration/feature-matrix.md) · [P7 逐项验收](../migration/P7-compatibility-matrix.md)

## Workspace 与依赖

箭头指向依赖，图展示各运行入口及核心约束。Tauri 使用独立的 Cargo workspace/lock，前端以 Tauri 命令和事件为边界。

```mermaid
flowchart TD
    UI[React / TypeScript] --> Desktop[Tauri]
    Desktop --> Daemon[notify-daemon]
    Desktop --> Sources[notify-sources]
    Desktop --> Config[notify-config]
    Desktop --> Channels[notify-channels]
    CLI[notify-cli] --> Daemon
    CLI --> Watch[notify-watch]
    CLI --> Sources
    CLI --> Channels
    Daemon --> IPC[notify-ipc]
    Daemon --> Watch
    Daemon --> Channels
    Watch --> Sources
    Watch --> Parser[notify-parser]
    Watch --> Types[notify-types]
    Channels --> Core[notify-core]
    Channels --> Config
    Channels --> State[notify-state]
    Channels --> Summary[notify-summary]
    Summary --> Config
    Core --> Types
    State --> Storage[notify-storage]
    Config --> Storage
```

| Crate | 职责 |
| --- | --- |
| `notify-types` | 版本兼容的事件、Session、Turn 和任务 DTO。 |
| `notify-core` | 按归一事件评估通知候选的 Session 门控与阈值 Policy；跨事件生命周期状态由 Source adapter 与 WatchSessions 维护。 |
| `notify-config` / `notify-storage` | 旧配置、ENV、默认值、扩展字段、写入锁与备份。 |
| `notify-state` | 旧任务计时、成功账本与跨进程投递 Claim；不持久化 Session 状态机。 |
| `notify-sources` | 九类软件的检测、安装、解析、生命周期归一及兼容 `notify-hook`。 |
| `notify-watch` / `notify-parser` | 原生文件事件、索引与对账，处理文件换代、JSONL 字节偏移和可中断的 seed。 |
| `notify-channels` / `notify-summary` | 多渠道并发投递、目标级重试和可选原文摘要。 |
| `notify-ipc` / `notify-daemon` | 单用户协议、服务和租约、SQLite 持久化队列，以及重启恢复。 |
| `notify-cli` | 参数、stdout/stderr、子进程包装、Standalone 和 Daemon 前端。 |
| Tauri + React | 已有桌面页面、设置 revision、Watch 租约和平台窗口生命周期。 |

Hook 在 Standalone 模式下由本次进程投递。在默认 Daemon 模式下，连接成功的 Hook 可在队列持久化后返回。系统通知最终呈现受 OS 权限控制。源日志跟随、入队和渠道响应各自有独立的性能指标。独立 `notify-hook` 兼容入口保留 `source-inbox` 与原始设置读取，属于冻结的 legacy 兼容路径；主路径由 `ai-reminder` 承担。 [Core](core-engine.md) · [Watch](watch-engine.md) · [通知](notification.md) · [IPC](daemon-ipc.md) · [桌面](desktop-integration.md) · [P7 性能](../performance/README.md)
