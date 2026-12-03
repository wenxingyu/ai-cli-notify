# P5 验收报告

2026-12-03。范围为常驻 Daemon、版本化 IPC、Hook ACK、Watch 租约和故障恢复。

## 交付

- `notify-ipc` 提供 Named Pipe 和 Unix Domain Socket、版本协商、1 MiB 帧上限和有界连接时间。 [协议与权限](../architecture/daemon-ipc.md)
- `notify-daemon` 提供 profile 单实例锁、SQLite WAL 持久化队列、请求幂等、重启恢复、配置重载以及 Watch 注册和注销。
- `ai-reminder daemon` 支持 `start`、`stop`、`restart`、`status`、`health`、`install`、`uninstall`、`autostart`、`reload-config`、`watch-status` 和 `test-notification`。
- Hook 在 450 ms IPC 预算内尝试取得持久化回执。投递结果独立查询。服务不可用时使用 Standalone，配置关闭 fallback 后可持久化待恢复的事件。Hook 与 Watch 继续共用 Core 和跨进程通知 Claim。
- Windows Task Scheduler、macOS LaunchAgent 与 Linux systemd 用户服务都以 profile 管理，并提供明确的卸载入口。

## 实际验证

| 检查 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check`、`cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | Windows 通过。 |
| `cargo test --offline --locked --workspace` | Windows 77 项通过。另有 1 项 Release Benchmark 通过显式命令运行。 |
| `cargo build --offline --locked --release --workspace` | Windows Release 工作区构建通过。 |
| 原生 Windows Named Pipe | 覆盖主版本不匹配、未知命令、P2 信封、断连重放、超长帧、4 个并发客户端投递 1,000 个事件、ID 内容冲突和不安全的队列目录。 |
| 恢复、Hook 与 Watch | 模拟 HTTP 证实 ACK 早于渠道结果、已确认待办在强制退出后恢复、回执超时后同一 ID 只投递一次、禁用 Standalone fallback 后重启恢复、Hook/Watch 共用 Claim、Watch 租约释放与配置重载。 |
| Windows Task Scheduler 隔离验证 | 临时带空格及非 ASCII 的 profile 通过安装、关闭和恢复 autostart、手动运行已注册任务、IPC 状态核验和卸载。已确认计划任务与运行进程均退出。 |
| Unix IPC 交叉编译 | `notify-ipc --all-targets` 通过 Linux x86-64、macOS x86-64 和 ARM64。完整 Daemon 交叉检查在 `ring` 缺少目标 C 编译器时停止。 |

[故障恢复、并发与 Benchmark](../../crates/notify-cli/tests/daemon.rs) · [IPC 传输](../../crates/notify-ipc/src/lib.rs) · [Daemon 服务](../../crates/notify-daemon/src/service.rs)

## Release 性能基线

Windows 11 x64，Intel Xeon Skylake，4 个逻辑处理器。测试使用隔离 profile，禁用通知渠道和 Watch。冷启动指进程未运行到首次健康回执，使用同一二进制与已初始化的 profile，多次启停之间保留操作系统文件缓存。热连接测试分别测量新建连接和复用连接的状态查询。四条连接各顺序提交 250 个事件，持久化 ACK 包含 SQLite WAL 提交。空闲 CPU 和内存使用 10 秒窗口。

| 观测 | 样本 | p50 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| 启动进程至状态回执 | 12 | 194.66 ms | 212.02 ms | 858.11 ms |
| 已运行 Daemon 的新连接与状态查询 | 50 | 1.84 ms | 2.95 ms | 4.82 ms |
| 复用连接查询状态 | 100 | 0.110 ms | 0.235 ms | 0.365 ms |
| 4 个并发客户端的持久化 ACK | 1,000 | 10.55 ms | 23.82 ms | 51.79 ms |

1,000 次持久化回执用时 3.18 s，队列处理完毕用时 7.06 s，两者均从提交批次开始计时。10.059 s 空闲窗口中进程 CPU 时间增加 62.5 ms，约为单逻辑核的 0.62%。窗口终点工作集为 14.32 MiB，私有内存为 3.99 MiB。冷启动样本较少，p99 为样本最大值。

```text
cargo test --offline --locked --release -p notify-cli --test daemon daemon_release_benchmark -- --ignored --nocapture
```

## 待确认与风险

- Linux 和 macOS 的原生运行、真实多用户越权负测、登录后自动触发和守护进程崩溃后的服务管理器拉起仍需对应环境验证。
- P4 的渠道去重继续保护恢复重放。远端已接收但本地完成记录尚未提交的崩溃窗口仍存在，显式跳过去重会扩大重复投递风险。持久化回执和最终渠道确认分别记录。
- 默认 Watch 注册为短租约，Daemon 重启后前台客户端重新注册。固定来源使用 `daemon.watchSources`。新增根目录或改变有效 Watch 参数会按 P3 的启动 Seed 规则重新附加。
- 手动 CLI `notify` 继续同步返回实际投递报告。快速 ACK 用于 Hook 和显式 Daemon 请求。
- P0 设计中的日志订阅、桌面配置 patch 与 Hook 管理 IPC 未进入本阶段，现有本地 CLI 命令仍可使用。

本阶段停在人工 Review。
