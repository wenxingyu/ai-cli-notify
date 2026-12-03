# Watch Engine

## P3 当前实现

| 层 | 职责 |
| --- | --- |
| `notify-watch::Backend` | 推荐原生后端监听日志根与其最近的现存父目录。最多排队 1,024 个提示。系统错误、队列溢出、目录变动及低频定时可以触发重注册和对账。 |
| `notify-parser::LineCursor` | 文件身份使用 Unix 设备/inode 或 Windows 卷序号/文件索引。追加按字节游标读取，跨批保存半行，遇到完整换行才解码。128 字节游标锚点协助识别在两次观察间截断并恢复大小的情况。 |
| `notify-watch::Engine` | 启动建立路径索引，平时更新有文件提示的条目。Claude 与 Gemini 跟随最新会话，Codex 跟随 Top-N 和近期增长的会话。Gemini 的原子快照替换沿用同一逻辑会话游标。Codex 也支持 SQLite/WAL 尾部和 TUI 日志。 |
| `notify-sources::WatchSessions` | 按来源维护工具周期、显式确认、Fork 历史、子任务屏蔽和静默窗口，由 Watch 引擎统一发出 Core 标准事件。 |
| `notify-cli` | 有界队列连接 Core 的通知结果和投递线程，继续使用 P1 与 Hook 共享的持久通知 Claim。 |

默认对账为 30 秒。`--interval-ms` 的默认值和取值兼容保留，较大的显式值延长兜底间隔。`AI_CLI_COMPLETE_NOTIFY_WATCH_RECONCILE_MS` 可指定 1 秒至 24 小时的对账周期。空闲时等待文件事件、Source 定时器或对账计时器。后端失败的最大重试间隔为 30 秒。

每文件每轮最多读取 2 MiB，单行上限 4 MiB，Gemini 快照上限 32 MiB。一次最多处理 64 个文件批次。Codex 最多跟随 1,024 个 Session，未选中的游标在对账时检查 10 分钟期限，达到容量时优先逐出旧游标。进程重启走受限 seed 和 Codex catch-up，通知成功指纹单独持久化。

无法读取的文件在下一次提示或对账重试。轮转文件须在补读前保持可访问。128 字节锚点无法识别完全保留锚点的历史前缀改写。原生后端语义及本地验证范围见 [notify 文档](https://docs.rs/notify/8.2.2/notify/) 和 [P3 验收报告](../migration/P3-acceptance-report.md)。

## P0 设计基线

原 Watch 使用定时扫描。Rust 目标以 OS 文件通知提示增量，保留可配置的定时 reconcile、启动遍历和后端降级。Windows、macOS、Linux/WSL 的递送语义需要分别实测。

1. 对能读取的最邻近父目录注册 Watch，发现 Source 目录或多层日期目录后补注册。合并同一路径短时提示，事件溢出、根重现、权限恢复或 watcher 失效时触发 reconcile。使用有界队列和分批扫描，限批期间保留重扫标记。
2. 索引路径、文件身份、长度、mtime、最后增长时间和发现序号。mtime 停滞仍用长度变化标记活跃；Codex 兼容 Top-N 与 seed catch-up。对逐出再附加与快速轮转分别验证。路径别名、rename/delete 和同名替换以 identity+generation 识别。
3. JSONL cursor 保存已经消费的字节位置和未完成尾行；增量缓冲按字节拼接，再按换行解码；保留 CRLF 和 UTF-8 跨块。失败不提交未消费游标，截断和身份替换开启新 generation；只提交已持久化事件对应位置。限制读批、行长和 malformed 行诊断量，真日志的大记录覆盖上限评估。
4. 各 Source 提供发现模式、seed 窗口、文件读取策略和完成提示。Claude 当前仅跟随最新 JSONL；Codex Session follower 各有状态，单独 TUI 失败监视与 SQLite/WAL 后端；Gemini 使用整份 JSON 快照、mtime、数组索引及 quiet timer。继续保留旧 Watch 日志 formatter。
5. 区分文件发现、完整记录读取、候选产生、去重/排队与渠道确认。按文件顺序提交事件，按 Session 排序执行，定时器绑定 generation，限流永不吞掉已确认 completion。上游路径临时不可用时指数退避并从 checkpoint 重新附加。

旧 Watch 在文件缩小时重置 offset/partial，跳过 JSON 解析错误，但以路径与长度为主，等大小替换和 UTF-8 跨读块需单列待验证。目标的文件通知丢失恢复需要通过禁用事件流、模拟溢出和强制取消后端测试，评价见[基准方案](../migration/performance-baseline.md)。
