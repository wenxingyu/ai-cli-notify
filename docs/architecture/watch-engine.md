# Watch Engine

原 Watch 使用定时扫描。Rust 目标以 OS 文件通知提示增量，保留可配置的定时 reconcile、启动遍历和后端降级。Windows、macOS、Linux/WSL 的递送语义分别实测。

1. 对能读取的最邻近父目录注册 Watch，发现 Source 目录或多层日期目录后补注册。合并同一路径短时提示，事件溢出、根重现、权限恢复或 watcher 失效时触发 reconcile。使用有界队列和分批扫描，限批期间保留重扫标记。
2. 索引路径、文件身份、长度、mtime、最后增长时间和发现序号。mtime 停滞仍用长度变化标记活跃；Codex 兼容 Top-N 与 seed catch-up。对逐出再附加与快速轮转分别验证。路径别名、rename/delete 和同名替换以 identity+generation 识别。
3. JSONL cursor 保存已经消费的字节位置和未完成尾行；增量缓冲按字节拼接，再按换行解码；保留 CRLF 和 UTF-8 跨块。失败不提交未消费游标，截断和身份替换开启新 generation；只提交已持久化事件对应位置。限制读批、行长和 malformed 行诊断量，真日志的大记录覆盖上限评估。
4. 各 Source 提供发现模式、seed 窗口、文件读取策略和完成提示。Claude 当前仅跟随最新 JSONL；Codex Session follower 各有状态，单独 TUI 失败监视与 SQLite/WAL 后端；Gemini 使用整份 JSON 快照、mtime、数组索引及 quiet timer。继续保留旧 Watch 日志 formatter。
5. 区分文件发现、完整记录读取、候选产生、去重/排队与渠道确认。按文件顺序提交事件，按 Session 排序执行，定时器绑定 generation，限流永不吞掉已确认 completion。上游路径临时不可用时指数退避并从 checkpoint 重新附加。

旧 Watch 在文件缩小时重置 offset/partial，跳过 JSON 解析错误，但以路径与长度为主，等大小替换和 UTF-8 跨读块需单列待验证。目标的文件通知丢失恢复需要通过禁用事件流、模拟溢出和强制取消后端测试，评价见[基准方案](../migration/performance-baseline.md)。
