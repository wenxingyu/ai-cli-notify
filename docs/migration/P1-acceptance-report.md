# P1 验收报告

2026-12-03。本阶段基于 [P0 功能矩阵](feature-matrix.md)、[协议兼容矩阵](compatibility.md) 和原项目 v2.20.0 固定提交 `c881bcc`，在现有工作区补齐 P1。现有 P2 Adapter 作为独立依赖供 CLI 接入。原项目是只读对照，当前实现停在人工 Review。

## 交付

| 要求 | 实现 |
| --- | --- |
| Cargo Workspace 与单向依赖 | `notify-types`、`notify-core`、`notify-config`、`notify-state`、`notify-cli` 和共享文件层 `notify-storage`。Core 仅依赖通用类型及序列化 |
| 统一事件 | TaskStarted、TaskCompleted、TaskFailed、UserInputRequired、SessionUpdated、SessionClosed、WatchActivity。事件携带来源、Session、Turn、父 Session、cwd、UTC 时间戳、事件 ID、payload 和扩展 |
| 状态机 | Idle、Running、WaitingForTools、WaitingForSubAgents、AwaitingUserInput、Completed、Failed、Cancelled。工具、子 Agent 与用户输入分别按 ID 门控。只允许明确事件产生完成候选 |
| 配置 | v2 默认值、UTF-8/UTF-16 BOM、legacy Feishu 开关/URL、旧摘要超时、dotenv 搜索顺序和源路由。未知字段保留，`config --set` 沿用已知字段浅 patch，`config --migrate` 原子保存并保留备份 |
| 状态与 Claim | 按 Source/cwd 计时，按 Session 保存 Core 状态。独立文件锁持有至结果返回。成功记录、全失败释放、跨进程等待、过期清理和上一代恢复均有测试 |
| CLI | `ai-reminder` 使用 Clap，提供 start/stop/notify/run/watch/paths/env-status/hooks/config/summary-test/telegram-check/help，以及 open-file/open-watch-log。JSON 模式与宿主 Hook stdout 分离，运行诊断送 stderr |
| 架构 | [P1 当前依赖与运行路径](../architecture/p1-implementation.md)，保留 P0 阶段图和原接口清单 |

Windows 本地 Release 可执行文件为 `target/release/ai-reminder.exe`。macOS 和 Linux 默认产物名为 `ai-reminder`。

```powershell
cargo build --release --locked
target/release/ai-reminder.exe paths
target/release/ai-reminder.exe config
target/release/ai-reminder.exe hooks status
```

## 实际测试

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | 通过 |
| `cargo test --offline --locked --workspace` | Windows 本机通过 35 项。19 项 P1 用例，16 项 P2 Rust 回归 |
| `node --test --test-reporter=tap tests/compatibility/cli.test.cjs tests/integration/upstream-engine.test.cjs tests/integration/p2-plugin-bridges.test.cjs` | 通过 9 项。P0 用例通过临时上游副本执行，P2 用例通过 Rust Hook 二进制执行 |
| `cargo build --offline --locked --release --workspace` | 通过 |
| `cargo bench --offline --locked -p notify-core --bench event_pipeline` | 通过，实测数值见下 |

Windows build 26200，Rust 1.98.1，Node 24.16.0。P1 新测试覆盖配置优先级与迁移、未知字段、损坏状态恢复、任务计时、Duration Threshold、CLI argv、JSON stdout、退出码、多个独立进程竞争、HTTP 失败、持有者被终止后的 Claim 释放、Gemini 的 Hook/Watch 去重，以及 Codex 初次附加空日志后的 Session ID 识别。网络测试使用本地 HTTP 服务或测试凭据。

## Release 性能实测

Core benchmark 预热 2,500 次后采集 25,000 个已归一化的 start/complete 事件对。p50 **400 ns**，p95 **800 ns**，p99 **1,000 ns**，最小 300 ns，最大 78,600 ns。

CLI 启动采样基于 Windows 进程创建、退出和双流捕获。冷样本每次使用新配置目录。热样本复用目录且先预热 8 次。操作系统文件缓存未清除，真实重启后的冷启动保留待测。

每条命令按冷、热各采集 20 次。时间为进程生命周期，内存为峰值工作集的中位数。

| 命令 | 冷 p50 / p95 (ms) | 热 p50 / p95 (ms) | 冷 / 热内存 p50 (MiB) |
| --- | ---: | ---: | ---: |
| `help` | 67.89 / 74.99 | 67.68 / 74.19 | 11.67 / 11.63 |
| `paths` | 70.53 / 88.23 | 68.99 / 72.20 | 11.70 / 11.70 |
| `config` | 69.33 / 72.56 | 68.13 / 73.38 | 11.72 / 11.72 |
| `notify`（低于 Duration Threshold） | 70.45 / 79.50 | 68.71 / 76.11 | 11.86 / 11.86 |

`notify` 样本包括 CLI 启动、配置读取、状态更新和阈值判断。复现脚本与采样记录见 [bench-p1.py](../../tools/bench-p1.py) 和 [Release CLI 原始样本](p1-release-cli-samples.json)。

## 兼容性与剩余验收

- P0 默认参数、老配置和通用 stdout 合同由本机测试对照。Clap 对未知选项返回错误，旧解析器通常忽略未知参数。错误诊断、部分 Hook 管理结构化失败码和帮助文本仍有差异。Watch 诊断按本阶段要求送 stderr，磁盘日志保持原行格式。
- 现有九种 P2 Adapter 仍负责具体 Source 生周期。独立 CLI 的 JSONL/快照 Watch 已接入共享去重和基础投递。Codex SQLite/WAL 与 TUI 日志、完整文件事件重附加与 OS identity 仍由后续 Watch 阶段验收。
- 本层提供基础 Webhook、Gotify、Telegram、SMTP、桌面和声音实现。Feishu 高级卡片模板、Telegram 富文本兼容、Windows 焦点联动、旧系统平台提示、所有服务的线上契约与 macOS/Linux 运行仍需验收。摘要可选，桌面/声音可提前投递，网络渠道按 P0 行为在摘要失败后降级为原文。
- 原 JSON 计时与普通指纹可读。旧进程的专用 claim 目录与新 Rust 状态锁互相独立。迁移时保持同一数据目录的通知运行时唯一。远端成功与本地账本提交之间仍存在结果未知窗口，端到端 outbox 和对端幂等留待后续验收。
- `state.json.bak` 保留最近一个有效代际。文件故障恢复可退回这一代。缺少有效备份时保持原文件并返回错误。配置损坏时读取回默认及 stderr 提示，显式写入需修复前置配置。
- Daemon 参数沿用现有 P2 客户端。P1 的本机验证面向独立 CLI，共用 Core 的完整 Daemon 与桌面应用尚未交付。

本阶段实现与实测记录已交付，停在人工 Review。
