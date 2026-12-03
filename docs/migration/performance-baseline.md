# 性能基准方案

原实现与 Rust 使用同机配对、相同 fixture、设置/User 环境、输出通道和时钟。源码 Node 与原打包程序分开报告，Node 冷/热均启动新进程，热是缓存已热。Rust 同时报告新进程 CLI 和已经运行 daemon 的 client+daemon。当前已测原源码 CLI 的三项热启动。P3 已加入 Windows Codex Watch 短窗空闲和并发对比，原方案中的长窗、其他来源及主机仍待测。 [P3 实测](P3-acceptance-report.md#release-性能)

## 指标与方法

| 指标 | 旧入口和测量窗口 | 输入规模、采样和结果 | 原项目 |
| --- | --- | --- | --- |
| CLI 冷启动 | 外部单调时钟从 spawn 到 exit 并 drain stdout/stderr；help、paths、config、被过滤 notify 单列 | 独立重启/还原 VM 快照每轮 20 次，有已知无缓存的宿主另记。报告 p50/p95、退出和字节校验 | 待测 |
| CLI 热启动 | 同命令先 20 次 warmup，再新进程计时 | 每命令 100 次，交错旧/新顺序，分别开/关 stdout capture | 已测源码 help/paths/config（capture 开）。其它目标和打包 CLI 待测 |
| Watch 空闲 CPU 和内存 | 确认附加、无追加，预热 1 分钟后取 5 分钟进程及子进程 | 无目录、200 文件、10k 文件，各 5 次；CPU core-s、% 单核，RSS/Private Bytes max/p50/p95，磁盘读/唤醒数；分别测各 Source/全开 | 待测 |
| 文件发现延迟 | producer 写盘 close 后到首次 following 日志或内部 discovery span | 空根晚创建、分层目录、rename/续写、mtime 停滞；各 100 次，记录遗漏率。旧 interval 按 500/1000/5000ms 分组 | 待测 |
| JSONL 增量读取 | 发现后至记录消费。旧版受控 probe 单独标注，黑盒另外给 append→候选 | 1/10/1000 条、32B 到 1MiB、半行/UTF-8/截断/文件替换、历史 1/50/500MiB；输出 read bytes、CPU、p50/p95/p99、成功数 | 待测 |
| 通知事件处理 | 归一候选→policy+dedupe+排队；另外测 producer→本地服务接收→聚合返回 | 本地 webhook/Gotify 固定响应 0/50/500ms，模拟 503/429；摘要关闭与延迟模拟单列，记录可靠性和 drop/重复 | 待测 |
| 多 Session | Codex JSONL 与并发 Hook，各 Session/Turn 有唯一标识 | 1/5/20/100 session，每项十轮；默认 Top-N 和显式覆盖各记，输出吞吐、遗漏/重复数、队列峰值、延迟、内存 | 待测 |
| Daemon IPC | 本地 client 发送到响应，分别握手+首请求、持续连接、订阅负载下 PING 或 status | 1k/10k 请求，1/16/64 客户端，p50/p95/p99、吞吐、背压；额外测重连。原项目无同种 IPC，可另量桌面侧 sidecar round trip | 不适用，Rust 待测 |

## 原源码 CLI 热启动实测

2026-12-03，Windows build 26200，Intel Xeon Skylake，Node v24.16.0，固定提交 c881bcc。使用临时 cwd、空显式 .env、无 settings 文件及隔离应用目录。每个命令独立启动 Node，轮换三个命令顺序。每个命令预热 20 次后取 100 次，Python `perf_counter_ns` 测量 spawn、退出并读取两个输出流的总时间。每次断言退出码 0、stderr 为空及关键输出字段。p95 用 nearest-rank。此采样使用现有共享 Windows 宿主，主机后台负载、缓存与电源策略未受控。[原始纳秒样本](warm-cli-samples.json)

| 源码命令 | 样本数 | 最小 ms | p50 ms | p95 ms | 最大 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| `help` | 100 | 432.07 | 493.09 | 569.04 | 628.54 |
| `paths` | 100 | 434.51 | 495.74 | 560.43 | 602.77 |
| `config` | 100 | 434.07 | 494.71 | 570.00 | 685.28 |

## 复现实验

1. 固定原 commit、Node/打包版本、目标 cargo profile、OS build、CPU、核心数、内存、文件系统、WSL 存储位置与电源模式。使用同一临时数据根、禁用真实网络/声音/桌面，用本地 sink 收集。
2. 固定 fixture SHA-256、写入节奏、触发顺序、reconcile 周期、quiet 与 grace；使用同一单调时钟给 producer 和 sink 打点。旧观察点若只见日志，从日志定义记录时刻，不猜测内部阶段时间。
3. 冷样本注明重启/快照策略，热样本注明 warmup。记录原始 CSV/JSONL：版本、平台、进程种类、重复编号、场景、workload、duration_ns、cpu_ns、rss_bytes、expected/received、重复与失败原因。不要过滤长尾；超时单独计数。
4. 先确认通知集合、输出签名、状态进展、失败路径相同，再比较分位数和资源。报告取样数、散布、噪声和置信范围。性能目标在测得旧基线后由 Review 确定。
