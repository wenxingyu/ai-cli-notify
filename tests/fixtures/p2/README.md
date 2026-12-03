# P2 Source 事件样本

样本按原项目 `c881bcc0eac1bccc83fef05c6929ad959f1661c6` 的测试输入和安装桥生成格式重建。会话 ID、路径和文本均为占位内容。它们可用来回放真实协议字段，来源类型是上游可执行测试和测试替身。通过实际客户端采集后脱敏的独立样本仍待补充。

| 文件 | 上游证据与事件 |
| --- | --- |
| `claude.json` | `tests/claude-sdk-session-filter.test.js` 的 Stop，`../claude/tool-cycle.jsonl` 补工具周期 |
| `codex.json` | `tests/codex-hook-context.test.js` 的 UserPromptSubmit/Stop 与 session/turn ID；原多 Session/Fork 和异步输入依据 `watch-codex-multi-session`、`watch-codex-async-lifecycle` |
| `gemini.json` | `tests/gemini-hook-stdout.test.js`、`engine-hybrid-routing` 的 AfterAgent 与快照范围 |
| `opencode.json` | `tests/opencode-hook.test.js` 所用的 idle/error 联动，保留 `session.status` legacy 非嵌套 payload |
| `zcode.json` | `tests/zcode-hook-context.test.js` 及 Stop 原始回复优先级 |
| `deepseek.json` | `tests/deepseek-hook-context.test.js` 的 TurnEnd，源事件序列另见 P2 bridge 集成测试 |
| `grok.json` | `tests/grok-hook-cli.test.js` 的主回合、prompt ID、end_turn 与时间戳 |
| `antigravity.json` | `tests/antigravity-hook-cli.test.js` 的 PreInvocation/Stop、NO_TOOL_CALL、fullyIdle |
| `herdr.json` | `tests/herdr-hook-context.test.js` 的 done/blocked 转换。`herdr-host.rs` 提供安装、启用、状态与卸载的进程替身 |
