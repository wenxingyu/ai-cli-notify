# P3：Rust Watch Engine — 事件驱动监听

## 目标

替换原 Node.js Watch 实现，提升空闲资源占用和事件发现效率，同时保持通知准确性。

## 1. 文件事件

优先使用 notify 封装操作系统文件监听：
- Windows：验证 ReadDirectoryChangesW 后端行为
- Linux：验证 inotify 行为
- macOS：验证 FSEvents 行为

不得假设文件系统事件绝不丢失。建立低频 reconciliation 机制，作为事件丢失、目录变化和 watcher 错误的恢复手段，而非默认高频轮询。

## 2. JSONL Follower

实现：
- 初次 Attach 与 Seed
- 增量 Append
- Partial Line
- UTF-8 多字节边界
- LF/CRLF
- 文件截断
- 文件轮转
- Rename/Delete
- 文件被其他进程持续打开
- 多 Session 并发

维护文件 Offset 与 Session Cursor。文件变化时只读取新增区域；必须处理文件大小回退、inode/file identity 变化和游标失效。

## 3. Source Watcher

至少按 P0 范围迁移 Claude、Codex、Gemini Watcher。每个 Watcher 负责对应日志格式和生命周期解析，统一向 Core 发送标准化事件。

保留原项目已有 Quiet Period、工具调用延迟判断、子 Agent 抑制、Fork 历史处理、Session 切换和活动追踪规则。

## 4. 完成判断

不能把“文件停止增长”当作任务完成的充分条件。

结合 Source 明确完成事件、最后用户 Turn、Assistant 输出、工具调用状态、子任务状态、Quiet Period 和 Session 状态。只有满足对应 Source 的完成规则才允许通知。

## 5. 可靠性

实现 watcher 自动重连、文件事件丢失后的对账、低频兜底扫描、句柄释放、资源限制、Session 过期清理和监听目录动态调整。

## 6. 测试与性能

测试 1/10/100 个 Session、大型 JSONL、高频 Append、并发更新、文件轮转、空闲 CPU、内存增长和事件发现延迟。

分别测量：
- OS 事件到 Watcher 收到
- 文件增量读取
- JSONL 解析
- 标准事件交给 Core

## 交付

- notify-watch
- notify-parser
- Source Watcher
- JSONL 增量解析
- 跨平台测试
- 压测工具
- `docs/migration/P3-acceptance-report.md`

所有原 Watch 回归用例必须通过或逐项记录差异。完成后停止，等待 Review。
