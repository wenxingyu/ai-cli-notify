# P2 Source 事件样本

有两组 Windows 客户端实采文件。采集使用隔离配置和本机模拟模型服务，发送固定测试提示。样本保留所需字段及类型，会话 ID、路径及绝对时间已替换。其余 JSON 按原项目 `c881bcc0eac1bccc83fef05c6929ad959f1661c6` 的测试和桥接格式构造，用于协议回放。

| 文件 | 上游证据与事件 |
| --- | --- |
| `claude.json` | `tests/claude-sdk-session-filter.test.js` 的 Stop，`../claude/tool-cycle.jsonl` 补工具周期 |
| `claude-client-stop.json`、`claude-client-sdk.jsonl` | Claude Code 2.1.322 的 `-p` 入口实际发出的 Stop stdin 和同一回合日志。日志保留 user/assistant 所需字段，实测 `entrypoint=sdk-cli`、`promptSource=sdk` |
| `codex.json` | `tests/codex-hook-context.test.js` 的 UserPromptSubmit/Stop 与 session/turn ID；原多 Session/Fork 和异步输入依据 `watch-codex-multi-session`、`watch-codex-async-lifecycle` |
| `codex-client-task-complete.jsonl` | Codex CLI 0.139.0 的 `exec` 回合实际写入的七条 JSONL，保留 Session、Turn、助手输出和显式 `task_complete`，时间整体平移。Hook stdin 仍用上游协议样本 |
| `gemini.json` | `tests/gemini-hook-stdout.test.js`、`engine-hybrid-routing` 的 AfterAgent 与快照范围 |
| `opencode.json` | `tests/opencode-hook.test.js` 所用的 idle/error 联动，保留 `session.status` legacy 非嵌套 payload |
| `zcode.json` | `tests/zcode-hook-context.test.js` 及 Stop 原始回复优先级 |
| `deepseek.json` | `tests/deepseek-hook-context.test.js` 的 TurnEnd，源事件序列另见 P2 bridge 集成测试 |
| `grok.json` | `tests/grok-hook-cli.test.js` 的主回合、prompt ID、end_turn 与时间戳 |
| `antigravity.json` | `tests/antigravity-hook-cli.test.js` 的 PreInvocation/Stop、NO_TOOL_CALL、fullyIdle |
| `herdr.json` | `tests/herdr-hook-context.test.js` 的 done/blocked 转换。`herdr-host.rs` 提供安装、启用、状态与卸载的进程替身 |
