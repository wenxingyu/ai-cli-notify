# P0 测试样本

运行入口见[测试基线](../../docs/migration/test-baseline.md)。样本是依据固定源码和所列上游测试构造的最小可公开输入。字节来自手工构造或原默认配置导出，无真实用户日志和凭据。时间戳由运行脚本按需要平移，避免历史时间触发 seed 抑制。

| 样本 | 定位 | 来源或状态 |
| --- | --- | --- |
| `config/settings-defaults.json` | v2 全字段 | 原 `src/default-config.js` 导出 |
| `config/legacy.json` | v1 通知和应用字段 | 由 `legacy-config.js` 与原示例构造，由 CLI-02 验证 |
| `claude/tool-cycle.jsonl` | user/tool_use/tool_result/final | 依据 `claude-sdk-session-filter.test.js`；W-CLAUDE 使用 |
| `codex/completion.jsonl` | session_meta、user、task 完成 | 依据 `watch-codex-multi-session.test.js`；W-JSONL 使用 |
| `codex/fork-cases.json` | Fork/子 Session/同 cwd 活动的最小重放计划 | 对应原 suite 有可执行覆盖，自有 driver 待接 |
| `hooks/gemini-after-agent.json` | AfterAgent 最小输入 | 依据 `gemini-hook-stdout.test.js`，CLI-01 使用 |
| `hooks/source-events.json` | 余下适配器的 stdin 合同样本或双路径输入 | `tests/*hook-context*.test.js` 与原 hooks 观察；作为 Rust 适配用例输入 |
| `watch/file-scenarios.json` | append、truncation、丢事件、重新附加 | W-JSONL 覆盖 append 与截断；其余待验证 |
| `delivery/receiver-scenarios.json` | 503 重试、并发 barrier、部分成功 | 503 复用原 suite；I-DELIVERY 使用并发设置 |
