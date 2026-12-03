# P2 验收报告

审计对照原项目 v2.20.0 / `c881bcc0eac1bccc83fef05c6929ad959f1661c6`。2026-12-03 实现 Source Adapter、Hook 安装器、原生 Hook 可执行入口和测试。新工程起点仅含 P0 材料，新增了本阶段所需的最小 Cargo workspace。原项目工作树和 Git 引用保持原状。

**验收状态：已完成本地实现与 Windows 验证，保留下列真机、真实样本和运行集成项等待 Review。**

## 接入实现

| Source | 校验或事件契约 | 安装器 |
| --- | --- | --- |
| Claude Code | Stop、transcript 首部 SDK 与尾部输出、子 Agent、工具调用和 tool_result、整回合 quiet、失败分流 | Claude legacy flat 迁入 nested，保留 matcher 和未知字段 |
| Codex | UserPromptSubmit/Stop、session/turn 与冻结时长；Watch task_complete、旧 final_answer/空 phase、输入请求/ACK、Fork、子 Agent、goal 与多 Session | `hooks.json` 保留两事件、Stop async 120s、保留别处 Handler 与用户信任步骤 |
| Gemini CLI | AfterAgent 及旧 payload、摘要上下文、同 transcript scope 的 Hook/Watch 去重 | flat→nested，旧 Handler 扫描，自有项替换 |
| OpenCode | 原生成 ESM 保留 `session.status` idle、`session.idle` 和 `session.error`、查询可见正文 | 全局 Plugin；原生 argv 直启 Rust，保留同名用户脚本 |
| ZCode | UserPromptSubmit/Stop、ENV 与 cwd/session fallback、首个 Stop 时长、静默 stdout | process + argv，保留外围配置，按原行为启用 runner |
| DeepSeek Harness | 官方 Host observer 回合过滤、TurnEnd 负载、成功回合、可见回复和稳定键 | 本地 ESM bundle、手工注册预览、macOS Desktop mount/注册保护 |
| Grok CLI | prompt/stop、end_turn、子 Agent 过滤、按 session/prompt、Claude 兼容共存 | 专属 checksum 文件，保护外来和用户改动 |
| Antigravity | PreInvocation/Stop、fullyIdle、终止原因、当前调用及公开 transcript 回复、allow JSON | 命名块、严格所有权、Win/POSIX 命令引号 |
| Herdr | `herdr-plugin` 协议、idle/error 与既有命名空间 | 插件注册/启用/重连、ENV 和 bridge；已有插件或含用户配置的插件卸载时仅断开自己的桥 |

Rust 公共 `SourceAdapter` 定义全部要求的方法。Watch wrapper 为每个 Source 分发 transcript/snapshot，Source 内保留自己的生命周期和完成条件。独立的 `ClaimStore` 使用 OS 文件锁和成功标记，正常退出或进程终止可让等待者获得锁。P2 的接受边界为事件入队，真正渠道成功后提交的 claim 由消费者接入。OpenCode 和 DeepSeek 使用原 host 要求的 ESM 入口，两个 host 插件发起的命令均为原生二进制路径。第三方运行时脚本沿用上游 ISC 许可。

## Hook 配置和运行

配置变更使用文件类型检查、同一安装器的进程间锁、备份和同目录原子替换。旧 JSON 格式或第三方配置无法安全识别时返回错误并保留内容。并发非合作编辑者仍可能在最终检查后修改目标，安装重要外部 profile 前应留出独立验证窗口。Herdr 与 DeepSeek 的第三方注册与多个独立文件存在跨文件边界，单个文件原子写不等同于外部注册事务。

```powershell
cargo build --locked -p notify-sources
$hook = (Resolve-Path target/debug/notify-hook.exe).Path
& $hook hooks status
& $hook hooks preview --target codex
# 指定已有本地 daemon 时，通过下列参数配置生成的 Hook。
& $hook hooks preview --target codex --daemon-endpoint '\\.\pipe\notify-local'
```

在 macOS 或 Linux 通过 `target/debug/notify-hook` 运行，daemon endpoint 是现有 Unix domain socket 的绝对路径。运行 `hooks install --target SOURCE` 或 `hooks uninstall --target SOURCE` 才改用户配置。

| 模式 | 已实现边界 |
| --- | --- |
| 独立 | `notify-hook notify --source … --from-hook` 读 stdin、使用来源开关/阈值、以 P0 风格指纹加锁去重、原子写入 `source-inbox/*.json` |
| Daemon | 指定 `--daemon-endpoint` 后，使用 Unix socket 或 Windows named pipe，按长度前缀 JSON 执行 hello 与 event.ingest，校验接收回执。未知结果返回错误以便调用方决定恢复 |
| Host stdout | Gemini/Codex/DeepSeek `{}`，Antigravity Stop `{"decision":"allow"}`，Grok/ZCode 静默，原生 stdout 不混入诊断。CLI 管理入口的通用错误和汇总 DTO 有 P2 实现差异 |

目录中尚无可消费这些事件的投递引擎或可部署 daemon。P2 验证至入队与 IPC 回执。下游消费者负责渠道送达和送达后的 claim 结果。独立模式在收件箱 rename 前保存待发布记录，恢复时根据目标文件判断本次是否已发布。测试覆盖 rename 前后两种中断。消费事务、过期清理及实际掉电恢复留待持久化集成验收。

## Windows 本机测试

- Rust 本机测试覆盖九个 Source 的解析与无效输入、去重、子任务过滤及 Hook 安装；覆盖配置保留、备份、幂等、空格/非 ASCII 路径的真实 Windows shell 调用，以及 Windows named pipe 握手回执。
- 额外的两项 ESM 测试用 host 替身加载实际生成的桥，进程实际调用编译后的 `notify-hook`，观察 OpenCode idle/error 和 DeepSeek 用户回合入队。
- `cargo fmt --all --check` 与 `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` 通过。
- `cargo test --offline --locked --workspace` 通过 **16 项**，包含 2 项单元和 14 项集成测试。`node --test tests/integration/p2-plugin-bridges.test.cjs` 通过 **2 项**。执行环境为 Windows build 26200、Rust 1.98.1、Node 24.16.0。
- 依赖通过临时 Cargo 缓存直接从 crates.io 下载。宿主配置的 rsproxy 返回 HTTP 504，全局 Cargo 配置保持原状。

## macOS / Linux 检查

Windows 进程已运行三种 Platform 配置模式下的文件、引号、保留和卸载断言。`cargo check --offline --locked --workspace --all-targets --target <triple>` 对 `aarch64-apple-darwin`、`x86_64-apple-darwin` 和 `x86_64-unknown-linux-gnu` 均通过。三系统原生测试矩阵已写入本地工作区，实际 macOS、Linux runner 结果与客户端行为待验。

## 尚未确认与风险

- 每种 Source 都有形状与来源明确的可重放样本。九种客户端的实机采集、脱敏复核和不同 host 版本验证尚未完成，详见 [样本出处](../../tests/fixtures/p2/README.md)。
- macOS Desktop 真机挂载、配置注册/重启、Unix socket 实际运行、Linux 上 Herdr 的真实 server 命令与平台权限待验。Windows 的 Herdr 测试使用可执行替身。
- 文件发现、增量跟随、SQLite/WAL、Codex TUI 文本后端和下游通知仍由后续组件对接。P2 Watch 部分可接收已读取的 JSONL 与 Gemini snapshot，通过 adapter 归一，P0 真实文件发现和 seed 规则尚需运行集成。
- 原 `hooks install` 文本与部分 JSON 错误码不完全一致。安装对无法确认所有权的文件采取保全策略，ZCode 的 runner enable 变更和 Herdr 不移除外部既有注册已列为 Review 决策。
- Draft IPC v1 应与后续 daemon 对端锁定协议。客户端不自动降回独立模式，避免在 IPC 已入队但回执丢失时立即第二次落盘。

## 交付位置

- [Workspace 清单](../../Cargo.toml) · [Source Adapter API](../../crates/notify-sources/src/adapter.rs) · [Hook 原生入口](../../crates/notify-sources/src/bin/notify-hook.rs)
- [Rust 安装与集成测试](../../crates/notify-sources/tests/hooks.rs) · [Host bridge 集成测试](../../tests/integration/p2-plugin-bridges.test.cjs) · [跨平台测试配置](../../.github/workflows/p2-source-tests.yml)
- [P0 协议矩阵](compatibility.md) · [P0 测试基线](test-baseline.md)

P2 当前实现与本地验证已完成，停在 Review。
