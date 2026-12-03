# P3 验收报告

2026-12-03。对照原项目 v2.20.0 固定提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`、[P0 测试基线](test-baseline.md) 和 [兼容矩阵](compatibility.md)。Rust CLI 的 `watch` 已使用新引擎。

## 交付

- `notify-watch` 用原生文件通知监听日志根和父目录，按提示更新索引。默认每 30 秒对账，处理目录晚创建、监听器异常和事件丢失。
- `notify-parser` 按文件身份及字节偏移增量消费 JSONL，处理半行、多字节 UTF-8、LF/CRLF、截断回长、轮转、同名替换和开放写入句柄。
- Claude 保留最新会话、工具周期、SDK/子 Agent 过滤及静默期。Codex 支持多 Session、历史 Seed、显式完成和确认、Fork、JSONL、SQLite/WAL 与 TUI 终止错误。Gemini 保留快照会话、用户回合清理和 Hook/Watch 去重。 [架构与资源边界](../architecture/watch-engine.md)

## 已执行验证

| 验证 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check`、`cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | Windows 通过 |
| `cargo test --offline --locked --workspace` | Windows 53 项通过。新增 3 项 JSONL Follower、10 项 Watch 集成，覆盖原生回调、目录轮转重注册、模拟丢事件、mtime 停滞和 1/10/100 并发。原有 CLI Hook/Watch 回归也通过。 |
| `cargo build --offline --locked --release --workspace` | Windows 通过 |
| 上游隔离副本 `node --test --test-reporter=tap tests/watch-*.test.js tests/claude-sdk-session-filter.test.js` | 26 项通过。PowerShell 展开文件列表，并仅从测试进程环境清除 APPDATA 与应用数据目录覆盖，确保 Claude 的旧测试读取测试自己的临时 HOME。初次继承 APPDATA 的运行中该项失败。 |
| `node --test --test-reporter=tap tests/compatibility/cli.test.cjs tests/integration/upstream-engine.test.cjs tests/integration/p2-plugin-bridges.test.cjs` | 9 项通过，涵盖隔离上游 CLI、Watch 与渠道回归，以及原生 Hook 插件桥。 |
| `cargo check --offline --locked -p notify-parser -p notify-watch --all-targets --target <triple>` | `x86_64-unknown-linux-gnu`、`x86_64-apple-darwin`、`aarch64-apple-darwin` 均通过。ReadDirectoryChangesW 已在 Windows 本机运行，inotify 和 FSEvents 待原生运行。 |

## 上游 Watch 回归对照

| 原项目用例 | Rust 证据或差异 |
| --- | --- |
| Claude Watch SDK、interactive opt-out | 大日志头 SDK 标识和实际 transcript 样本通过。P2 回归覆盖 opt-out。 |
| Claude 工具调用周期 | 原 fixture 增量回放通过。中间 tool_use/tool_result 跨过静默期仍无通知。 |
| Codex async ACK 后从用户响应项、用户事件、新 Turn Context、新 TaskStarted 恢复 | 四种来源事件在实际 Follower 集成中逐一通过。 |
| Codex 同步回答不清除另一个异步问题 | 同一回合先后 ACK 异步和同步问题，后续完成仍受阻，通过。 |
| Codex 陈旧 mtime 的增长会话 | 未注入文件提示，通过低频对账捕获被 Top-N 排除的日志追加。 |
| Codex 无子任务 metadata 的 Session 独立处理 | 同 Turn ID、同输出的 1/10/100 个独立 Session 均收到完成。 |
| Codex task_complete 无 last_agent_message | 用 content 数组完成，Rust 回归通过。 |
| Codex active goal 结束前屏蔽、同 cwd 不阻塞其他 Session | 两会话并行，目标暂停投递不阻塞独立 Session，通过。 |
| Codex Desktop 子 Agent、guardian | 原用例通过。Rust 按两个独立 JSONL 文件回放 subagent 与 guardian metadata，均抑制通知。 |
| Codex 从文件头加载 Seed 尾部之外的子任务 metadata | 使用超过 400 KiB 的子 Agent 文件复现并通过。 |
| Codex Seed 之间的新 Fork Turn | Rust Follower 回放 Attach 后、首个 Seed 批前追加的记录，标记为 live。Fork 首个自身 Turn 有单独回放。原 Node 调度交错未逐步复刻。 |
| Codex 分批补写父 Fork 历史 | 文件追加的父历史被屏蔽，通过。 |
| Codex 缺少 thread_settings_applied 的新 Fork Turn | 通过文件名找到父 transcript，首个非父 Turn 完成通过。 |
| Codex 显式 request_user_input 与 request_user_input_async | 两种工具都归一到确认事件，CLI 使用原确认开关。上游问题文案和详细跳过日志逐字一致性待验。 |
| Codex TUI 后台 WARN 403 | WARN 被忽略，随后带 ANSI 的终止失败通过同一 TUI Follower 上报。 |
| Gemini 新用户回合、切换文件清空旧输出 | Rust 覆盖新回合静默期取消、跨文件取消旧计时、原子快照及 Hook/Watch 去重。 |

[JSONL 回归](../../crates/notify-parser/tests/follower.rs) · [Watch 回归](../../crates/notify-watch/tests/watch.rs) · [跨平台工作流](../../.github/workflows/p2-source-tests.yml)

## Release 性能

在同一 Windows x86-64 主机上运行。管线基准每种规模 30 次单独追加，读取一份约 32 MiB 的历史日志，另执行每 Session 10 个 Turn 的并发突发。耗时使用单调钟，从 producer 开始写入到第一个原生回调，以及从写入到 Core 消费。各内部段按相同批次分别计时。该基准不运行通知渠道。 [管线采样](p3-watch-pipeline-samples.json)

| Session | 写入→原生回调 p50/p95 (ms) | 读取 p50/p95 (µs) | 解析 p50/p95 (µs) | 归一 p50 (µs) | Core p50 (µs) | 写入→Core p50/p95 (ms) | 并发突发 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0.436 / 0.527 | 102.5 / 131.7 | 16.9 / 24.5 | 41.2 | 8.5 | 14.07 / 16.76 | 10 Turn，13.4 ms |
| 10 | 0.441 / 0.624 | 111.9 / 174.6 | 17.3 / 24.4 | 40.2 | 8.4 | 12.92 / 16.35 | 100 Turn，36.5 ms |
| 100 | 0.437 / 0.645 | 139.0 / 244.8 | 19.4 / 27.0 | 42.5 | 8.5 | 11.97 / 15.58 | 1,000 Turn，172.2 ms |

突发计时包含生产者写入、事件排队和引擎消费，三个规模都收到全部预期完成，均未触发基准中的兜底对账。内部段统计量分别取样，中位数不可相加作为端到端耗时。

CLI 进程基准在全部 Session 附加后取 10 秒短窗。禁用通知渠道，按磁盘日志计数，测得的耗时包含 Core 和无渠道决策。CPU 百分比相对一个逻辑核。工作集取突发前后两个点，0.000% 表示短窗内未观测到 CPU 计时增量。该窗口短于 Rust 默认对账间隔，长时间空闲和周期对账成本仍待测。 [进程采样](p3-watch-process-samples.json)

| 进程 | Session | 空闲 CPU | 空闲末/突发后工作集 (MiB) | 峰值工作集 (MiB) | 记录结果 | 突发耗时 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust Release | 1 | 0.000% | 11.23 / 11.36 | 11.36 | 10/10 | 0.054 s |
| Rust Release | 10 | 0.156% | 11.29 / 11.49 | 11.59 | 100/100 | 0.210 s |
| Rust Release | 100 | 0.000% | 11.54 / 12.40 | 13.24 | 1,000/1,000 | 1.614 s |
| Node 上游源码 | 1 | 0.000% | 63.43 / 67.38 | 67.38 | 10/10 | 1.960 s |
| Node 上游源码 | 10 | 0.312% | 64.06 / 69.40 | 70.06 | 100/100 | 17.550 s |
| Node 上游源码 | 100 | 0.781% | 66.87 / 69.99 | 69.99 | 1/1,000 | 30.001 s 时截止 |

上游 100 Session 的同配置重测同样在截止前只记录到 1 个结果。表中耗时是观察截止时间，未观察到的结果是否会在更长窗口出现待测。样本来自单台 Windows 主机，由相同 Python 测试驱动分别启动 Node v24.16.0 和 Rust Release。

复现命令

```powershell
cargo bench --offline --locked -p notify-watch --bench watch_pipeline
python tools/bench-p3.py target/release/ai-reminder.exe --idle-seconds 10 --turns 10
```

对比原项目时增加 `--upstream`，指向隔离归档的 `ai-reminder.js`。

## Review 边界

- Watch 只跟随 Claude 和 Gemini 各自的最新会话，多 Session 并行基准对应 Codex。Codex Auto 可以随 JSONL 或 SQLite 出现而切换，原 Node Watch 在启动时选定后端。SQLite/WAL 测试覆盖兼容格式的尾部字节和回退选择基础能力，真实 SQLite 页边界、压缩及不同客户端版本待验。
- 文件游标为进程内状态。重新启动时从受限 Seed 恢复语义，由持久化通知指纹提供跨进程去重。确认已送达的通知与每条输入游标的一体化事务待后续阶段。文件不可访问或轮转时已删除的未读字节依赖写入方保留。
- 对账、文件打开和解析存在上限。单行超过 4 MiB 会记录诊断并在下一个换行恢复，快照超过 32 MiB 等待下次可读版本。路径索引对非常大的日志树按扫描预算处理，超过 32,768 条目录项的树暂未获得全量覆盖。
- 磁盘 Watch 日志沿用日期文件及时间戳。与上游详细诊断的文案存在差异。其他原生系统的回调、后台休眠和真实数据跨轮转行为待真机确认。

本阶段停在人工 Review。
