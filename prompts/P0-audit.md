# P0：原项目审计与 Rust 迁移基线

## 角色与上下文

你是一名资深 Rust 系统架构师，负责将 `ZekerTop/ai-cli-complete-notify` 迁移为独立的 Rust 高性能通知引擎。

原项目：<https://github.com/ZekerTop/ai-cli-complete-notify>

工作目录约定：
- 当前目录：新 Rust 工程。
- 原项目：`../ai-cli-complete-notify`，只读参考。
- 如果目录不存在，先明确报告，不要猜测路径或自行替换来源。

## 本阶段目标

本阶段只做审计、架构设计和测试基线，不实施核心功能迁移。

必须完整阅读原项目 README、CONTEXT.md、package.json、src、src-tauri、src-ui、tests、构建脚本、配置样例和许可证文件。若目录结构与描述不同，以实际仓库为准并记录差异。

## A. 完整功能矩阵

建立 `docs/migration/feature-matrix.md`。每项记录：
- 原始模块/文件
- 功能描述
- 输入与输出
- 业务规则及边界条件
- Rust 目标模块
- 依赖关系
- 对应测试/Fixture
- 优先级
- 验收标准
- 审计状态（已确认/部分确认/待确认）

不得遗漏任何 Source、通知渠道、CLI 命令、桌面功能和配置项。

## B. 协议兼容矩阵

建立 `docs/migration/compatibility.md`，记录：
- 原配置 JSON Schema、默认值、未知字段处理
- ENV 变量及优先级
- Hook 配置格式和 Payload
- CLI 命令、参数、退出码、stdout/stderr 行为
- JSON 输出格式
- Watch 日志格式
- Tauri 命令、事件及数据契约
- 数据目录、状态文件和路径规则
- 历史配置迁移规则

## C. 测试基线

建立：
- `tests/fixtures/`
- `tests/compatibility/`
- `tests/integration/`
- `docs/migration/test-baseline.md`

重点覆盖：
- Claude 工具调用周期、Stop、子 Agent 过滤
- Codex task_complete、turn_id、多 Session、Fork、父子 Agent
- Gemini Hook/Watch 去重
- Hook/Watch 双路径去重
- JSONL 追加、Partial Line、截断、轮转、Rename
- 通知失败、重试、Claim 释放
- 多通道并发投递

只能将真实存在且可执行的原测试标记为已执行。对源码中发现但缺少测试的规则，创建待验证用例，不得伪造测试结果。Fixture 必须脱敏，不得包含真实 Token 或个人敏感数据。

## D. Rust 总体架构

建立：
- `docs/architecture/overview.md`
- `docs/architecture/core-engine.md`
- `docs/architecture/watch-engine.md`
- `docs/architecture/notification.md`
- `docs/architecture/daemon-ipc.md`
- `docs/architecture/desktop-integration.md`

明确：
- Workspace 与 Crate 依赖图
- Core 事件模型
- Source Adapter / Channel Adapter 接口
- Session 生命周期
- Completion State Machine
- Dedupe 与跨进程 Claim
- 状态持久化
- IPC 协议与安全边界
- 错误处理、恢复和降级机制
- Standalone 与 Daemon 共用 Core 的方式

## E. 性能基线方案

建立 `docs/performance/baseline-plan.md`，定义：
- 原 CLI 冷启动、热启动
- Watch 空闲 CPU、内存
- 文件事件发现延迟
- JSONL 增量读取耗时
- 通知事件处理耗时
- 多 Session 并发
- Daemon IPC 延迟

不能虚构原项目性能数据。无法实测的指标标注待测，并写明测量环境、工具、重复次数和统计口径。

## F. 许可证与供应链审计

检查主项目许可证、UI 资源、图标、音效、第三方依赖和打包资源。建立 `docs/migration/license-audit.md`。不得仅根据仓库根目录许可证推断所有资源均可自由复用。

## 禁止事项

- 不修改原项目。
- 不实施大规模 Rust 编码。
- 不擅自修改或删减原 UI。
- 不以减少功能作为性能优化。
- 不把 AI Summary 变成核心通知依赖。
- 不虚构测试、性能或兼容性结论。

## 完成标准

交付完整功能矩阵、兼容性矩阵、架构文档、测试基线、性能基准方案、许可证审计和 Crate 依赖图。

输出 `docs/migration/P0-acceptance-report.md`，明确已审计、待确认、迁移风险和下一阶段前置条件。

P0 完成后停止，等待人工 Review，不自动进入 P1。
