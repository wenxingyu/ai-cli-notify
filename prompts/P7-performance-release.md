# P7：性能优化、兼容回归与正式发布准备

## 目标

完成所有 Source、Watch、通知渠道、Daemon 和 Desktop 的全量集成，形成可发布的跨平台产品。

## 1. 兼容性验收

逐项对照 P0 功能矩阵：
- CLI 命令和语义
- JSON 配置与默认值
- ENV
- Hook 配置
- 通知通道和 Payload
- Source 特殊 Session 规则
- 桌面页面和 UX
- 历史边界行为

每项标记通过、部分通过、未实现或不适用，并附测试证据。未迁移功能必须显式列出。

## 2. 正确性压力测试

覆盖：
- 100 个并行 Session
- 多目录监听
- Codex 多进程
- Claude 子 Agent
- 大型 JSONL
- 高频文件追加
- Daemon 重启
- IPC 断连
- 多渠道并发
- 网络超时
- 通知失败与重试

重点确保不提前通知、不漏通知、不重复通知。

## 3. 性能目标

以下是目标，不是既定实测结果：
- Hook 热启动 P95 ≤ 50ms
- Core 纯内存事件处理 P95 ≤ 20ms
- IPC 热连接 P95 ≤ 5ms
- Watch 空闲 CPU 接近 0%
- CLI/Daemon 核心内存目标 ≤ 30MB
- 文件事件到解析完成 P95 ≤ 50ms

必须区分冷启动/热启动、单进程/多进程、事件处理/系统通知呈现、纯内存/持久化操作。

每项报告 P50、P95、P99、最大值、样本量、测试环境和命令。目标未达成时记录瓶颈，不得通过删功能降低开销。

## 4. Release 优化

检查 LTO、Codegen Units、Strip、Panic Strategy、依赖体积、不必要 Tokio Features、重复序列化、内存分配、文件读取和锁竞争。每项优化必须由 Benchmark 证明有效。

## 5. 安全与供应链

检查 IPC 权限、文件权限、Hook 命令注入、凭证保护、日志脱敏、配置备份、TLS 校验、依赖漏洞和第三方许可证。

## 6. 发布平台

目标：
- Windows x64
- Windows ARM64（依赖支持时）
- macOS Intel
- macOS Apple Silicon
- Linux x64
- Linux ARM64（依赖支持时）

输出 CLI、Daemon、Tauri 安装包、Portable 包（如支持）、校验和、SBOM、Release Notes、安装/升级说明和配置迁移说明。

## 7. 最终文档

完善 README.md、README_zh.md、docs/architecture、docs/performance、docs/migration、docs/installation 和 docs/troubleshooting。

## 完成标准

所有功能矩阵项有明确验收结论；测试真实执行；性能数据可复现；已知问题分级；许可证审计完成。

输出 `docs/migration/P7-release-report.md`。完成后停止，不擅自发布 GitHub Release。
