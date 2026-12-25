# P7 Release 性能基线

实测环境为 Windows 11 Pro x64 build 26200，Intel Xeon Skylake 虚拟机，8 逻辑 CPU、16 GiB RAM，Rust 1.98.1 (MSVC)、Python 3.14.5、Node 24.16.0。使用锁定依赖的 Release 构建，保留系统缓存、防护软件与持久化行为。分位数用 nearest-rank。25 和 30 样本的 p99 等于最大值。原版实测和覆盖范围见 [P0/P3 基线](../migration/performance-baseline.md)。

## 目标与结果

| 测量路径 | n | p50 | p95 | p99 | 最大值 | 结果 |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Codex Stop，Standalone 新 profile，进程到退出（ms） | 25 | 116.618 | 138.173 | 154.463 | 154.463 | 新建状态和实际回环投递，OS 缓存未清理 |
| Codex Stop，Standalone 热 profile，进程到退出（ms） | 100 | 116.435 | 126.758 | 136.871 | 139.514 | **高于 50 ms** |
| Codex Stop，Daemon 热 profile，进程到持久回执后退出（ms） | 100 | 110.537 | 122.074 | 126.213 | 128.665 | **高于 50 ms** |
| Codex Stop，Standalone 热 profile，进程到 HTTP 测试端点接收（ms） | 100 | 93.227 | 102.651 | 113.837 | 114.250 | 回环 HTTP |
| Codex Stop，Daemon 热 profile，进程到 HTTP 测试端点接收（ms） | 100 | 107.208 | 119.799 | 124.755 | 126.063 | 回环 HTTP，包含队列调度 |
| Core，纯内存 Started + Completed（µs） | 25,000 | 0.600 | 1.100 | 1.300 | 64.100 | p95 ≤ 20 ms |
| IPC，已连接 GetStatus（ms） | 100 | 0.075 | 0.131 | 0.481 | 0.972 | p95 ≤ 5 ms |
| IPC，新连接与协商后 GetStatus（ms） | 50 | 1.105 | 1.479 | 1.738 | 1.738 | 连接与协商成本 |
| IPC，4 个并发连接持久化 ACK（ms） | 1,000 | 9.448 | 26.822 | 114.282 | 223.029 | SQLite WAL FULL 同步 |
| Daemon start，新进程至状态查询（ms） | 12 | 255.113 | 682.025 | 682.025 | 682.025 | 同一 profile 反复启停，缓存未清理 |
| 文件回调到读取、解析、Source 归一，1 Session（ms） | 30 | 16.032 | 19.169 | 19.787 | 19.787 | p95 ≤ 50 ms |
| 文件回调到读取、解析、Source 归一，10 Session（ms） | 30 | 13.236 | 18.373 | 19.108 | 19.108 | p95 ≤ 50 ms |
| 文件回调到读取、解析、Source 归一，100 Session（ms） | 30 | 2.651 | 14.076 | 14.845 | 14.845 | p95 ≤ 50 ms |
| 写入到系统文件回调，100 Session（ms） | 30 | 0.431 | 0.649 | 0.821 | 0.821 | 写入调用前起表 |
| JSONL 增量读取，100 Session（ms） | 30 | 0.121 | 0.184 | 0.213 | 0.213 | 单次更新内读阶段 |
| JSONL 解析，100 Session（ms） | 30 | 0.018 | 0.028 | 0.234 | 0.234 | 单次更新内解析阶段 |
| 写入到 Core 处理结束，100 Session（ms） | 30 | 3.164 | 14.474 | 15.294 | 15.294 | 排除持久化和渠道 |

Hook 回环端口逐个确认真实正文和一对一匹配。热 profile 使用 10 次预热。首轮与编译及桌面验收并行时，Standalone 和 Daemon 的 p95 分别升到 384.875 和 174.569 ms。表中使用独立的第二轮。两轮都高于目标。轻量 CLI 热 `help` p50 已达 80.917 ms，说明进程启动与调度显著影响整条路径。Standalone 还包含配置、文件 Claim 及同步渠道，Daemon 还包含协商与 SQLite ACK。当前证据无法在 Windows loader、主机调度或防护软件之间精确归因。OS 通知实际呈现、第三方公网延迟与进程冷缓存启动均待测。

## 空闲和负载

| 工作负载 | n | p50 | p95 | p99 | 最大值 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Watch 1 Session，空闲 CPU（% 单核） | 36 | 0 | 0 | 0 | 0 |
| Watch 10 Session，空闲 CPU（% 单核） | 36 | 0 | 1.563 | 3.126 | 3.126 |
| Watch 100 Session，空闲 CPU（% 单核） | 36 | 0 | 1.563 | 3.127 | 3.127 |
| Watch 100 Session，空闲工作集（MiB） | 36 | 11.734 | 11.742 | 11.742 | 11.742 |
| CLI 热 help 峰值工作集（MiB） | 100 | 11.832 | 11.883 | 11.898 | 11.898 |
| Standalone 热 Hook 峰值工作集（MiB） | 100 | 14.789 | 14.848 | 14.898 | 15.031 |
| Daemon 热 Hook 客户端峰值工作集（MiB） | 100 | 15.645 | 15.707 | 15.719 | 15.734 |
| Daemon 1000 次入队后，空闲工作集（MiB） | 1 | 15.820 | 15.820 | 15.820 | 15.820 |

Watch 分别采样 36 个约 1 秒的窗口，整段时间覆盖低频对账。1、10、100 Session 的平均 CPU 分别为 0%、0.260%、0.217% 单核。100 Session 压力一共处理 1,000 唯一回合。Engine 内用 100 个写入线程在约 32 MiB JSONL 场景完成，耗时 157.283 ms。独立 Watch 进程禁用外部通知，通过日志确认 1,000/1,000，耗时 1.812 s。Daemon 四连接的 1,000 次持久 ACK 总墙钟 3.373 s，后台消费结束共 6.925 s。Daemon 空闲在 10.071 s 内用了 15.625 ms CPU，私有内存约 3.95 MiB。CLI、Watch 及本次 Daemon 观测均低于 30 MB。这里的单次 Daemon 采样只代表该负载后空闲工作集，Daemon 峰值和长时间压力内存待测。

## 复现

在工程根目录顺序执行。在已有其它构建或 CPU 重载时，重复 Hook 试验并单独记录负载。

```powershell
New-Item -ItemType Directory -Force artifacts/p7 | Out-Null
cargo build --release --locked -p notify-cli -p notify-sources --bins
python tools/bench-p7-hook.py target/release/ai-reminder.exe --samples 100 --cold-samples 25 --warmup 10 --output artifacts/p7/hook-serial.json
python tools/bench-p1.py target/release/ai-reminder.exe --samples 100 --warmup 10 --output artifacts/p7/cli-process.json
cargo bench --locked -p notify-core --bench event_pipeline | Set-Content -Encoding utf8 artifacts/p7/core-pipeline.json
cargo bench --locked -p notify-watch --bench watch_pipeline | Set-Content -Encoding utf8 artifacts/p7/watch-pipeline.json
python tools/bench-p3.py target/release/ai-reminder.exe --idle-seconds 36 --idle-samples 36 --sessions 1 10 100 --output artifacts/p7/watch-process.json
cargo test --release --locked -p notify-cli --test daemon daemon_release_benchmark -- --ignored --nocapture | Tee-Object -FilePath artifacts/p7/daemon-benchmark.log
```

## Release 与代码路径检查

| 检查 | 处理 |
| --- | --- |
| LTO、codegen units、panic | 两个 workspace 继续使用 Cargo Release 默认值（未配置跨 crate LTO，默认 codegen units，panic unwind）。本轮保留诊断路径和可比性，尚无同主机对照支持变更。 |
| PE 符号、可执行体积 | MSVC `dumpbin /headers` 确认默认 CLI COFF 符号数为 0。CLI 约 10.56 MB，独立 PDB 约 5.71 MB。PDB 留在构建目录，发行包省略。 |
| 依赖与 Tokio | Windows CLI 的启用依赖无 Tokio。Tauri 使用的 Tokio 特性包括 `fs`、`io-util`、`sync` 和 `rt-multi-thread`，来自上游 GUI runtime。SBOM 用于审查 SQLite、TLS、GUI 及前端依赖的体积与边界。 |
| 序列化、内存分配 | IPC v1 帧先序列化 JSON 再拼装长度前缀。Core 的单回合已在微秒量级，连接热路径 p95 0.131 ms。保留现有协议及分配行为。 |
| 文件读取 | JSONL 通过增量偏移和有界 seed 读。100 Session 的读取、解析 p95 各低于 0.2 ms。保留文件身份、截断检测和对账。 |
| 锁与持久化 | Daemon 持久化 ACK p95 26.822 ms，明显高于热状态查询。保留 SQLite WAL FULL 同步和跨进程 Claim。该对照不单独量出锁等待和 fsync。 |

原始样本由命令写到 `artifacts/p7`。归档摘要保留所有测试点的分位数和单位。 [实测摘要](p7-windows-x64.json)

Strip 对照使用 `cargo rustc --locked --release -p notify-cli --bin ai-reminder -- -C strip=symbols`。两份 EXE 均为 10,558,464 字节，以每组 25 次和 5 次预热比较。热 `help` p95 从 93.490 ms 到 96.472 ms，热 `notify` 阈值拦截的 p95 从 99.553 ms 到 97.170 ms。两项时延变动方向不同且体积一致，发行构建保留原设置。额外保存 `reference-compare.json` 和 `strip-compare.json`。

## 启动开销分析（2026-12-25）

Windows 11 Pro x64 build 26200 同主机复测（Python `subprocess`，环境变量仅保留系统项，40 次样本，nearest-rank）：

| 进程 | 中位 p50 | p95 | 说明 |
| --- | ---: | ---: | --- |
| `cmd.exe /d /c exit` | 51.57 ms | 58.75 ms | 主机进程创建下限 |
| `notify-hook.exe help`（1.26 MB） | 48.64 ms | 55.26 ms | 轻量二进制的启动参考 |
| `ai-reminder.exe help`（默认 opt-level 3，10.55 MB） | 84.25 ms | 99.52 ms | 仅解析参数，不读配置或状态 |
| `ai-reminder.exe help`（opt-level `"s"`，8.25 MB） | 77.71 ms | 90.40 ms | 同代码，体积减少 21.8% |

同代码 Release profile 对照（`tools/bench-p7-hook.py`，30 样本、5 预热、8 冷启动）：

| 路径 | 默认 opt-level 3 p50 / p95 | opt-level `"s"` p50 / p95 |
| --- | ---: | ---: |
| standalone warm | 124.42 / 136.09 ms | 116.09 / 130.86 ms |
| daemon warm | 109.97 / 122.65 ms | 100.41 / 114.35 ms |
| standalone new profile | 163.73 / 173.52 ms | 159.95 / 217.58 ms |

基于以上同机证据，根 workspace 保留 `[profile.release] opt-level = "s"`（主要面向启动与二进制体积，当前二进制 8,252,928 字节，`notify-hook` 1,035,776 字节）。另外尝试过 `lto = "thin"`：二进制从 10,522,624 字节增至 10,723,840 字节，standalone warm p50 115.91 ms、daemon warm 114.11 ms，无改善并已回退。

结论：`opt-level = "s"` 带来约 7–9% 的启动/Hook 延迟改善，但 full hook p50 仍约 100–116 ms，高于 50 ms 目标。该主机单次 `CreateProcess` 基线已约 50 ms，`ai-reminder` 与轻量二进制的约 30–40 ms 差异主要与镜像大小/装载及主机防护扫描相关，不是通知逻辑本身。要在该环境达到 50 ms 全链路目标，需要独立轻量 Hook 前端或调整主机/扫描环境；后续改动应以同机 `cmd.exe` 基线归一化后对比。
