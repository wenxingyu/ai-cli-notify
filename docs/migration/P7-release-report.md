# P7 性能与发行验收

2026-12-04。上游契约固定在 v2.20.0、提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`。本阶段已在 Windows x64 生成并核查本地候选包，进入人工 Review。完整跨平台发行、Windows Hook 50 ms 目标以及桌面供应链清关尚未完成。

## 兼容性判定

P0 的 53 条功能逐条核查，18 项通过、34 项部分通过、1 项未实现。CLI、配置和 ENV、九类 Source、三类 Watch 来源、全部渠道与桌面功能均有结论。原版独立 Node 通知包装和 readline 配置向导未迁移同名入口。Windows 桌面采用系统 Toast/Shell 提示，旧 WPF 浮窗样式与原始音频未迁移；v2.21 起 Windows 改用原生 Win32 桌面卡片与原生 SAPI/Beep/MCI 声音实现。钉钉默认 Markdown、渠道诊断脱敏以及摘要默认零等待属于已记录差异。 [逐项矩阵和证据](P7-compatibility-matrix.md)

正式宿主证据仍有限。Claude 有真实客户端的 SDK Stop 实采和过滤测试，Codex 有真实 `task_complete` 步骤及原生 shell 调用。其他客户端主要依赖脱敏协议 fixture、插件 host 替身和本地端到端测试。真实 Source 信任流程、云端帐号送达、系统提示显示与回焦各自待实机验收。 [Source 证据](P2-acceptance-report.md) · [渠道证据](P4-acceptance-report.md)

## 正确性与压力测试

| 检查 | 实际结果 |
| --- | --- |
| Cargo 格式、Clippy 与 TypeScript | 两个 Rust workspace 格式/Clippy、TypeScript 类型检查通过。 |
| Rust 工作区、Tauri | 工作区 79 项通过，基准单独执行。Tauri 6 项通过。 |
| 上游及原生插件契约 | 在隔离的上游归档上重跑。CLI、Claude 工具周期、Codex JSONL、Gemini 跨路径、通道并发和两套原生插件桥共 9 项通过。 |
| 100 Session、大型 JSONL、高频追加 | Release Engine 使用 100 个并行写入线程和约 32 MiB JSONL，断言 1,000 个唯一 Session/Turn 全部解析且重扫无重复。独立 Watch 进程报告 1,000/1,000。 [基准代码](../../crates/notify-watch/benches/watch_pipeline.rs) |
| 多目录监听、Claude 子 Agent | 新增三根目录的 Windows 原生文件事件回归。并发处理 Claude、Codex 和 Gemini，工具周期在静默期前不完成，三条各出一次，重扫无重复。子 Agent、SDK、工具中间态、Fork 历史、丢失事件和文件换代另有回归。 [Watch 测试](../../crates/notify-watch/tests/watch.rs) · [Hook 测试](../../crates/notify-sources/tests/hooks.rs) |
| Codex 多进程、Daemon 重启、IPC 断连 | 通过多进程 Claim 竞争、重复事件、放弃与超长帧恢复、超时保持 durable ID、Daemon 被强制结束后恢复 ACK 任务。四连接 1,000 次持久化 ACK 和幂等重放通过。 [CLI 测试](../../crates/notify-cli/tests/cli.rs) · [Daemon 测试](../../crates/notify-cli/tests/daemon.rs) |
| 并发投递、超时与重试 | 模拟 HTTP/SMTP 覆盖不同渠道并发、429/5xx 补发、部分成功、连接失败与接收结果未知。Hook 复跑对本机端点逐个核对正文及唯一性。 [投递测试](../../crates/notify-channels/tests/delivery.rs) |
| 浏览器桌面回归 | Chrome 158。20 张页面/滚动基线及加载态、关闭弹窗一致。启动错误态差异 0.436%，与 P6 的新错误文案一致。Watch 恢复、测试交互、主题与配置同步通过。 |
| Windows 便携原生 | Windows 系统 PATH 下启动，通过显示/托盘隐藏、单实例恢复、静默重启、Daemon 强杀恢复和租约释放。首次 UI Automation 未找到测试按钮。加入导航等待后重跑，WebView2 真实按钮成功送达回环 HTTP 端点。两次退出都出现 WebView2 窗口类注销警告，测试通过。 |

超时且远端接收结果未知时抑制自动重发。远端接收和本地 Claim 确认之间仍可能在崩溃时出现重发窗口。压力测试并未证明不支持幂等键的公网服务能做到端到端恰好一次。 [队列与恢复契约](../architecture/daemon-ipc.md)

## 性能

| P7 目标 | Windows x64 实测 | 结论 |
| --- | --- | --- |
| Hook 热启动 p95 ≤ 50 ms | Standalone 126.758 ms，Daemon 122.074 ms，各 100 样本 | 未达到 |
| Core 纯内存处理 p95 ≤ 20 ms | 单 Started + Completed 1.100 µs，25,000 样本 | 达到 |
| IPC 热连接 p95 ≤ 5 ms | 已连接 GetStatus 0.131 ms，100 样本 | 达到 |
| Watch 空闲 CPU 接近 0% | 1/10/100 Session 的整段平均为 0% / 0.260% / 0.217% 单核 | 达到 |
| CLI/Daemon 核心内存 ≤ 30 MB | Hook 最高约 15.74 MiB，Daemon 负载后空闲约 15.82 MiB | 观测范围内达到，Daemon 峰值待测 |
| 文件事件到解析完成 p95 ≤ 50 ms | 1/10/100 Session 分别为 19.169 / 18.373 / 14.076 ms，各 30 样本 | 达到 |

Strip 对照未降低体积，时延结果不一致，保留现有构建设置。冷/热定义、样本量、持久化 ACK、通知测试端点、p50/p95/p99/max 及命令详见 [性能文档](../performance/README.md)和[可复核摘要](../performance/p7-windows-x64.json)。

## 产物与发布平台

Windows x64 的以下本地文件由锁定依赖构建，位于 `artifacts/p7/release/`。校验和覆盖三个包、两份 CycloneDX SBOM、许可归档和许可清单。

| 交付物 | 文件与核查 |
| --- | --- |
| CLI + Daemon | `ai-cli-notify-2.20.0-windows-x64-cli-daemon.zip`，实际解压并运行 `paths`、`daemon start`、`health` 及 `stop`。 |
| Windows 安装器 | `ai-cli-notify-2.20.0-windows-x64-setup.exe`，NSIS 已构建。7-Zip 校验归档完整并确认两个可执行文件。候选包未签名，真实安装及覆盖升级未执行。 |
| Windows Portable | `ai-cli-notify-2.20.0-windows-x64-portable.zip`，实际解压运行并完成原生桌面进程测试。 |
| SBOM 和许可 | `cli.cdx.json` 与 `desktop.cdx.json` 通过官方 CycloneDX 1.6 schema 和依赖引用验证。 `third-party-notices.zip` 含五份校验后的 MPL 源归档，`license-inventory.json` 记录剩余通知文本核查。 |
| 完整性 | `SHA256SUMS`，实际逐文件重算一致。 |

| 目标 | 状态 |
| --- | --- |
| Windows x64 | 发布候选已构建，原生便携与 CLI/Daemon 已执行。真实安装、升级、通知呈现和签名待验。 |
| Windows ARM64 | 未构建或真机验证。需 ARM64 MSVC、WebView2 和安装器覆盖。 |
| macOS Intel | 未构建整包或真机验证。已有 app/DMG 构建入口。 |
| macOS Apple Silicon | 未构建整包或真机验证。需补充通知权限、Dock、DeepSeek Desktop mount、公证及升级。 |
| Linux x64 | 未构建整包或真机验证。已有 AppImage/deb 构建入口。 |
| Linux ARM64 | 未构建或真机验证。需 ARM64 WebKitGTK、托盘、通知服务及打包环境。 |

[发布说明](P7-release-notes.md) · [安装、配置迁移与回退](../installation/README.md) · [故障排查](../troubleshooting/README.md)

## 发布待审事项

| 优先级 | 剩余事项 |
| --- | --- |
| 高 | 桌面锁仍有 quick-xml 两项公告，需要升级受影响传递依赖并重跑平台验收。npm 与 Rust CLI 漏洞复扫无命中。 |
| 高 | 公开分发前完成代码签名、资产授权和剩余第三方 notice 核对，并在各目标上跑真实安装和覆盖升级。 |
| 高 | Windows 热 Hook 超过 50 ms，优先隔离进程启动、配置、连接协商和持久化成本。保留投递准确性。 |
| 中 | 旧独立 CLI/向导入口、旧 WPF 表现和其他已记载协议差异需产品侧验收。 |
| 中 | 完成各 Source 的真实客户端验收及凭据隔离的渠道实机验收。补上 OS 呈现耗时和 Daemon 峰值内存数据。 |

[安全与许可审计](P7-security-and-licenses.md)

P7 在本地候选和人工 Review 处停止。GitHub Release 与远端引用均未发布。
