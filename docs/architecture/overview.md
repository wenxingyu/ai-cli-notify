# Rust 总体架构

P0 设计基线锚定 v2.20.0（c881bcc）。保留原有功能和消费者契约，迁移期间以原行为夹具对照适配器。优先把事件归一、状态推进、投递调度和接口兼容解耦。Rust workspace、Crate 名称与 IPC v1 均为设计，待人工 Review。

## Workspace 与依赖

[P1 当前实现](p1-implementation.md)记录已落地的 Crate、事件与持久化边界。下面的总图保留后续阶段的架构目标。

箭头指向依赖。平台 API、网络、文件扫描、数据库均在边界实现。所有公共 DTO 使用显式版本和序列化；内部状态类型与旧 JSON DTO 分离。

```mermaid
flowchart TD
    cli[notify-cli] --> ipc[notify-ipc]
    cli --> sources[notify-sources]
    cli --> config[notify-config]
    desktop[notify-desktop / Tauri] --> ipc
    daemon[notify-daemon] --> ipc
    daemon --> watch[notify-watch]
    daemon --> channels[notify-channels]
    daemon --> store[notify-store]
    daemon --> sources
    daemon --> config
    watch --> sources
    ipc --> core[notify-core]
    config --> core
    sources --> core
    watch --> core
    channels --> core
    store --> core
```

| Crate | 所有权 |
| --- | --- |
| notify-core | Source/Session/Turn 标识、事件、状态机、政策和 adapter/store 端口，纯时钟输入可重放 |
| notify-config | 旧配置/ENV 导入、默认值、扩展字段保留、设置快照，秘密解析分开 |
| notify-sources | 九种 adapter、Hook 生命周期与安装文档生成、日志解析、旧桥接模板 |
| notify-watch | 文件订阅、索引、reconcile、byte cursor、安静期调度 |
| notify-store | 持久化事务、租约、去重、outbox、投递结果和导入 |
| notify-channels | 各渠道及平台实现、摘要和输出格式 |
| notify-ipc | 本地协议 DTO、帧、版本协商和客户端 |
| notify-daemon | 单用户服务、运行时、队列、重试和事件发布 |
| notify-cli | 旧解析与 stdout/stderr/退出码、子进程包装、文件打开和服务启动 |
| notify-desktop | 现有 Tauri + React 表面与本地 IPC 代理、平台生命周期 |

## 实施顺序与退出门槛

| 阶段 | 任务 | Review 门槛 |
| --- | --- | --- |
| P0（本阶段） | 固定版本、功能/协议矩阵、运行证据、风险和性能方案 | 审阅待验证条目和行为差异 |
| P1 | 立 workspace，移植配置、CLI 兼容层、纯状态机和契约回放 | CLI 字节级、配置编码/迁移、状态机离线回放通过 |
| P2 | 移植 Hook 适配与安装，完成监听、重扫、Codex Session/Fork/确认处理 | 真客户端样本、双路径去重、文件轮转、断点故障注入通过 |
| P3 | 完成渠道、可选摘要、持久化 outbox 与本地 daemon IPC | 并发投递、恢复、延迟分位点及平台包基准通过 |
| P4 | 对接现有桌面与发行，切换安装路径和升级回退 | Windows/macOS/WSL 目标平台验证、原设置和 Hook 回退演练 |

跨阶段保持可回放样本。桌面 UI 保留既有交互；P0 审计后等待人工 Review。

相关文档：[Core](core-engine.md)、[Watch](watch-engine.md)、[通知](notification.md)、[Daemon IPC](daemon-ipc.md)、[桌面](desktop-integration.md)。
