# P1：Rust Core、Config、State、CLI 基础建设

基于 P0 已确认的架构、功能矩阵和兼容性矩阵实施。不得绕过 P0，也不得擅自改变公共接口。

## 目标

建立 Cargo Workspace，并实现：
- notify-types：共享领域类型
- notify-core：核心事件模型与状态机
- notify-config：配置读取、校验、迁移
- notify-state：状态持久化、去重与跨进程 Claim
- notify-cli：基础 CLI
- 日志、错误处理和测试基础设施

Crate 粒度以 P0 依赖分析为准，避免过度拆分。

## 1. 核心事件模型

统一事件至少包含：
- event_id
- protocol_version
- source
- session_id
- turn_id
- parent_session_id
- cwd
- timestamp
- event_type
- payload

事件类型按 P0 的真实生命周期梳理，可包括 TaskStarted、TaskCompleted、TaskFailed、UserInputRequired、SessionUpdated、SessionClosed、WatchActivity。不得强行将所有 Source 的语义简化成相同事件。

## 2. Completion State Machine

建立可测试的状态机，区分：
- 用户 Turn
- 工具调用
- 子 Agent
- Session
- 需要用户确认的交互

候选状态可包括 Idle、Running、WaitingForTools、WaitingForSubAgents、AwaitingUserInput、Completed、Failed、Cancelled。最终状态和迁移规则必须依据 P0 审计结果。

禁止仅通过文本关键词、问号或文件停止增长来推断任务完成。每个 Source 可以有自己的事件解释层，但 Core 状态转换必须统一、可审计。

## 3. 配置兼容

兼容原项目 JSON、ENV、默认值、全局/Source 级渠道开关、专属 Webhook、阈值、去重和 Summary 配置。

明确配置优先级并测试。未知字段不得静默丢弃。提供安全备份、校验和迁移报告。不要在日志中输出密钥。

## 4. State 与 Dedupe

实现：
- 任务开始时间记录
- 耗时计算
- 通知指纹
- Hook/Watch 跨路径去重
- 跨进程原子 Claim
- Claim 过期与清理
- 投递失败后的 Claim 释放
- 崩溃恢复与损坏文件处理

不得只依赖进程内 HashMap。先评估原状态文件兼容与并发安全方案；是否引入 SQLite 由证据决定，不为“架构先进”而增加不必要依赖。

持久化写入必须 crash-safe。明确一致性、锁和文件替换策略。

## 5. CLI

使用 Clap。根据 P0 兼容矩阵迁移原有命令，包括但不限于：
- start
- stop
- notify
- run
- watch
- paths
- env-status
- hooks
- config
- summary-test
- telegram-check
- help

要求：
- stdout 不混入诊断日志
- stderr 输出诊断
- 正确退出码
- Hook 支持 JSON stdin
- 机器可读 JSON 输出
- 路径含空格及非 ASCII 字符可用
- 参数和语义以原项目审计为准

## 6. 测试与性能

覆盖配置读取/保存/迁移、状态恢复、多进程去重、任务计时、阈值、CLI 参数、stdout/stderr、退出码、原子写入和并发竞争。

Release 模式记录冷/热启动、事件处理和内存基线。指标不得伪造。

## 交付

- 可运行 Rust CLI
- Core 类型和状态机
- 配置迁移工具
- 状态与去重实现
- 单元/集成/兼容测试
- 更新后的架构文档
- `docs/migration/P1-acceptance-report.md`

所有测试必须实际执行并记录命令、环境和结果。完成后停止，等待 Review。
