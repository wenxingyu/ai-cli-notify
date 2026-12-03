# P2 验收报告

2026-12-03。基于 [P0 功能矩阵](feature-matrix.md)、[P0 协议兼容矩阵](compatibility.md) 和原项目 v2.20.0 提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`，复核九个 Source Adapter 及其与 P1 CLI 的集成。Windows 已运行本地测试。macOS 和 Linux 的原生运行与七种客户端的实采样本待验。

## Source 事件及验证

| Source | 已实现事件与规则 | 实测证据及待验 |
| --- | --- | --- |
| Claude Code | `Stop`、transcript 首部识别 SDK、尾部取可见输出，忽略子 Agent 和未完成工具周期。Watch 复用 Source 内的 Turn 判断。 | Claude Code 2.1.322 实际运行包含空格和中文路径的 Rust Hook。用同一受控模型服务验证默认过滤 SDK，关闭过滤后投递成功。实际交互终端与真实工具周期待验。 |
| Codex | `UserPromptSubmit`、`Stop`、Watch `task_complete`、同步及异步 `request_user_input`、Turn、Fork、Parent/Child Agent、旧 `final_answer` 与空 phase。 | Codex CLI 0.139.0 实采 JSONL 验证显式完成及重放。通过实际 shell 启动安装的 Stop，验证同 Turn ID 的两个 Session 各投递一次。来自正式客户端的 Hook stdin 和 `/hooks` 信任交互待验。 |
| Gemini CLI | `AfterAgent`、旧 payload、flat 与 nested 配置状态查询和迁移、与同 transcript 的 Watch 去重。 | 两种旧配置形态、第三方选项和备份通过测试。P1 集成测试运行 Hook/Watch 双路径。实际 Gemini 客户端待验。 |
| OpenCode | 全局 Plugin 处理 `session.status` 的 idle、`session.idle` 与 `session.error`，取可见正文并调用 Rust。 | Node host 替身运行实际生成的 ESM 和 Rust 进程。真实 OpenCode/Bun host 待验。 |
| ZCode | `UserPromptSubmit`、`Stop`、ENV 会话与工作目录回退、首个 Stop 计时、静默 stdout。 | 原协议 fixture 和 process argv 回放。安装按上游启用用户级 runner，卸载保留 runner 状态。真机重启后加载待验。 |
| DeepSeek Harness | ESM observer 识别用户回合、成功 `turn/end`、`TurnEnd` Payload、可见输出、稳定键。 | Host 替身实际加载生成的 ESM 并调用 Rust。真实 Harness 注册，以及 macOS Desktop mount、配置注册与重启待验。 |
| Grok CLI | `UserPromptSubmit`、`Stop` 的 `end_turn`、子 Agent 过滤、按 Session/Prompt 去重、Claude 兼容共存。 | 原协议 fixture、带校验和的专属 Hook 文件和异常配置保全测试。真机 `/hooks` 重载与信任待验。 |
| Antigravity | `PreInvocation`、`Stop`、`fullyIdle`、正常终止原因、按调用提取公开 transcript 尾部及 allow JSON。 | 原协议 fixture、stdout、transcript 和命名块保全测试。真实客户端正常与异常终止回放待验。 |
| Herdr | `herdr-plugin` 桥，将 idle/error 归一为完成/失败并保留 Session，支持注册、启用及重连。 | 按上游行为建模的 Herdr 替身验证命令、重连及用户配置保留。真实 Herdr 服务及平台权限待验。 |

九个 Source 均有可回放样本。实采字段与从上游用例重建的样本分别标记。SQLite/WAL、Codex TUI 文本后端和完整 Watch 文件重附加未在 P2 实现。 [样本出处](../../tests/fixtures/p2/README.md)

## 安装器与运行模式

- 统一 `SourceAdapter` 管理检测、配置读取、状态、预览、安装、卸载、解析与归一。Claude、Codex、Gemini 的 Watch 生命周期也由各自模块判断。
- 安装使用绝对 Rust 可执行文件路径。JSON 配置更新在进程间锁内检查、备份并通过同目录原子替换。卸载只回收自有 Handler 或经过所有权校验的插件文件。共享 Hook 块中的 matcher、扩展字段与第三方 Handler 保留。OpenCode 和 DeepSeek 的 ESM 由各自宿主加载，桥接子进程直接执行 Rust。DeepSeek 任一 bundle 成员含用户改动时保留整个 bundle。
- P1 主入口 `ai-reminder hooks install` 生成独立投递 Hook。Hook 与 Watch 使用同一持久化投递 Claim。独立 `notify-hook` 入口仍提供 `source-inbox`，其回执表示入队。Windows 路径通过本机 shell 验证，POSIX 配置路径由平台模拟覆盖。
- `--daemon-endpoint` 将生成的 Hook 指向已有的本地 named pipe 或 Unix socket。客户端以长度前缀 JSON 协商并等待入队回执。Windows named pipe 的握手与转发已测试。主 CLI 在 endpoint 不可用时保留 Codex 的 `{}` stdout 和 stderr 诊断，退出 1。部署服务端和真实 daemon 联调留待后续阶段。

```powershell
cargo build --locked --release
target/release/ai-reminder.exe hooks status
target/release/ai-reminder.exe hooks preview --target codex
target/release/ai-reminder.exe hooks preview --target codex --daemon-endpoint '\\.\pipe\notify-local'
```

## 实际执行

Windows build 26200，Rust 1.98.1，Node 24.16.0。

| 命令或检查 | 结果 |
| --- | --- |
| `cargo fmt --all -- --check` | 通过 |
| `cargo clippy --offline --locked --workspace --all-targets -- -D warnings` | 通过 |
| `cargo test --offline --locked --workspace` | 41 项通过。其中 `notify-sources` 21 项，含 Windows named pipe、跨进程去重、安装后实际执行、旧配置迁移和已定制 bundle 保全。另有 1 项主 CLI 端到端安装与投递测试。 |
| `cargo build --offline --locked --release --workspace` | 通过，生成 `ai-reminder.exe` 和 `notify-hook.exe` |
| `cargo check --offline --locked -p notify-sources --all-targets --target <triple>` | `x86_64-unknown-linux-gnu`、`x86_64-apple-darwin`、`aarch64-apple-darwin` 均通过 |
| `node --test --test-reporter=tap tests/compatibility/cli.test.cjs tests/integration/upstream-engine.test.cjs tests/integration/p2-plugin-bridges.test.cjs` | 9 项通过，包含 7 项隔离上游回归和 2 项桥接测试 |
| 三种插件的旧安装升级 | 在临时配置目录运行上游安装，再由 `notify-hook hooks install` 升级 OpenCode、Grok 和 DeepSeek。三个配置均切换到原生可执行文件，原文件逐字节备份。 |
| Claude Code 与 Codex 客户端采样 | 两个隔离客户端使用本机模拟模型服务。Claude Code Stop stdin 和 SDK transcript、Codex `exec` 的 `task_complete` transcript 均已脱敏并进入 Rust 回放测试。 |

相比旧 CLI，部分 Hook 管理的人读文案、结构化失败码和卸载结果仍有差异。共享块保留用户字段后可能留下空的 Handler 列表。DeepSeek 与 Herdr 的外部注册横跨多个文件和进程，单文件的原子性只覆盖各自写入。macOS/Linux 仅完成目标平台编译检查和同一工作流下的配置测试定义，本地环境的真机运行待验。 [跨平台工作流](../../.github/workflows/p2-source-tests.yml)

[Adapter 接口](../../crates/notify-sources/src/adapter.rs) · [安装与生命周期测试](../../crates/notify-sources/tests/hooks.rs) · [主 CLI 端到端测试](../../crates/notify-cli/tests/cli.rs)

阶段停在人工 Review。
