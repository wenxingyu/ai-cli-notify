# P5：Rust Daemon 与 IPC

## 目标

实现可选常驻服务，避免频繁启动和重复初始化。Standalone 与 Daemon 必须共用 notify-core 和同一套完成判断逻辑。

## 1. Daemon 生命周期

支持 start、stop、restart、status、install、uninstall、autostart、health。实现单实例控制、异常退出恢复和重复启动处理。

服务安装方式必须符合各操作系统约定，并提供清晰卸载能力。

## 2. IPC

Windows 使用 Named Pipe；macOS/Linux 使用 Unix Domain Socket。若选择跨平台库，必须验证权限、并发、连接关闭和平台支持情况。

定义版本化 JSON 协议，请求至少包含：
- protocol_version
- request_id
- command
- payload

响应至少包含：
- protocol_version
- request_id
- success
- error
- payload

支持必要命令：
- Notify
- RegisterSession
- UnregisterSession
- WatchStatus
- GetStatus
- TestNotification
- ReloadConfig
- Shutdown

支持协议版本协商和未知命令错误处理。

## 3. Hook 快速 ACK

Hook 尽快连接 Daemon、提交事件并取得“已接收/已持久化”确认后退出。

必须区分 IPC 已接收和通知已送达，不能混淆。

Daemon 不存在或连接失败时，按配置降级 Standalone，不得丢弃事件或无限等待。明确超时、重试和去重语义，避免降级导致双重通知。

## 4. Watch 统一管理

Daemon 管理 Watcher 生命周期，避免多个 CLI Session 重复监听相同目录。支持 Session 注册/注销、配置热加载和资源释放。

## 5. 安全与恢复

处理 Daemon 崩溃、IPC 中断、重复/丢失消息、客户端超时、重启恢复、单实例锁、用户权限和消息伪造。

IPC 文件/管道访问必须限制在当前用户或明确授权主体，避免其他本地用户伪造通知或读取敏感信息。

## 6. 测试与性能

测试 IPC 冷启动/热连接、1000 次事件投递、多客户端并发、Daemon 内存、空闲 CPU、重启恢复、连接中断、消息幂等和 Standalone 降级。

## 交付

- notify-ipc
- notify-daemon
- Daemon CLI
- IPC 协议文档
- 生命周期管理
- 故障恢复与安全测试
- `docs/migration/P5-acceptance-report.md`

完成后停止，等待 Review。
