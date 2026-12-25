# Core Engine

> 当前运行时实现说明：CLI Hook、Standalone Watch、Daemon 与桌面测试对每条归一候选事件构造独立的 `Session::default()` 评估，再由 `Policy` 计算阈值与路由。跨事件生命周期、工具/子 Agent 门控与计时状态由 Source adapter 的 timing 文件和 `notify_sources::WatchSessions` 维护；`notify-core::Engine` 是纯内存状态机库，目前只用于单元测试与基准，不持久化。下文的状态表描述 Core 库的完整语义。

每个归一事件携带 `source, origin, session_id, turn_id?, parent_session_id?, generation, event_id?, occurred_at?, observed_at, cwd?, payload`。`origin` 区分 Hook、Watch、Plugin、Direct；`payload` 为 Started、UserInput、ToolStarted、ToolFinished、NeedsInput、InputAcknowledged、InputResolved、AssistantProgress、Completed、Failed、Cancelled、GoalChanged、HistoryBoundary。标注文本来源、错误分类、时间字段可信度，并保留 Source 专有 metadata。`ObservedAt` 和调度使用可注入单调时钟；展示、导入及可持久化日期使用 UTC，并由旧 formatter 输出原时区。

## 适配接口

| 端口 | 语义 |
| --- | --- |
| SourceAdapter::ingest_hook(raw, context) | 输出事件序列、跳过原因或可分类的解析错误与 Hook 响应策略 |
| SourceAdapter::ingest_record(raw, cursor, context) | 输出归一事件与 provenance，能区分 seed、继承和增量记录 |
| SourceAdapter::hook_plan(operation, config_snapshot) | 返回预览、读取与修改计划、验证以及仅可回收的自有条目 |
| StateStore::apply(key, expected_revision, transition) | 单事务推进状态和登记投递，重复事件可安全重放 |
| ChannelAdapter::deliver(request, deadline) | 返回渠道/目标标识、已确认/临时失败/永久失败/结果不明和诊断 |

九种 adapter 规则见[功能矩阵](../migration/feature-matrix.md)。Hook 策略优先保护 host 的 stdout；未知事件可忽略，运行错误通过内部诊断和旧 renderer 映射。单 Session 串行处理，跨 Session 并行。相同 cwd 无耦合，旧 `start/stop` 单独保留 `source::cwd`。

## Completion 状态机

| 当前阶段 | 信号 | 动作 |
| --- | --- | --- |
| 无活动回合 | 直接用户、明确开始或允许的 seed | 建立 Session/Turn 键，保存开始时间 |
| 运行中 | 工具调用、工具结果、流式输出、进度 | 更新活动和上下文，撤销旧 quiet 定时器 |
| 运行中 | 需要输入 | 记录独立请求 ID，显式确认通知进入自己的去重域 |
| 等待输入 | ACK、同步请求答案、匹配的恢复事件 | ACK 保持等待，只有对应请求解决才清除门槛 |
| 运行中或候选 | 明确完成/失败或适配器 quiet 到期 | 验证来源模式、父子角色、Fork 边界、目标状态和时长；终止或登记待投递 |
| 候选 | 新事件、换代、暂停目标、取消 | 通过 generation 淘汰旧定时器，保留可重放审计原因 |
| 待投递 | 某渠道成功、全部失败或租约失效 | 兼容映射为去重成功或允许再竞争，持久化每个目标结果 |

Codex 明确完成优先于推断，等待 token grace 并保留后续显式信号接管失败的机会。确认只有满足相应 Source 的既有投递/屏蔽规则才遮蔽完成；实际差异通过 oracle 锁定。Claude tool_result 属上一个用户回合，子链不推进根 Session。Fork bootstrap 期间仅归档历史，明确自身边界或原源码允许的证据后进入 live。

## 去重与持久化

保留原 Source 的键算法和命名空间，Codex session+turn，Gemini Session scope+内容，DeepSeek session+turn，Grok session+prompt，Antigravity conversation+本次调用，ZCode 起点+回合身份，其它路径用规范化短文本+cwd。测试直通 `--skip-dedupe` 独立处理。去重、per-turn 完成标记与确认状态分别建模。

Daemon 使用 SQLite outbox（WAL、`synchronous=FULL`）按事件 ID 和内容摘要持久化待投递任务与结果；CLI 与渠道侧使用 `state.sqlite3` 保存成功去重账本（首次访问从旧 `state.json` 导入），旧 `state.json` 仅保留 `start`/`stop` 任务计时和未知扩展字段。跨进程 Claim 使用固定分片文件锁覆盖发送窗口。崩溃恢复按未完成投递任务与释放的 Claim 重放。外部服务确认与本地提交之间存在结果不明窗口，记录状态并在兼容策略下决策重试。Hook 不共享无锁 JSON 写入。
