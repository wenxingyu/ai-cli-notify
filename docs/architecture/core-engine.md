# Core Engine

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

SQLite 单 daemon 写入，保存 Session checkpoint、输入请求、去重键、租约 owner/generation、投递计划和结果，建议 WAL。事务同步登记归一事件、状态、outbox；崩溃恢复按未完成租约和目标结果重放。外部服务确认与本地提交之间存在结果不明窗口，记录状态并在兼容策略下决策重试。旧 `state.json` 仅迁移可判定有效的任务和去重窗口，期间确保旧新所有者互斥；Hook 不共享无锁 JSON 写入。
