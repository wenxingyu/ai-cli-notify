# P2：Rust Source Adapter 与 Hook 集成

## 目标

将原项目全部 AI CLI 接入机制迁移到 Rust。Source 采用统一 Adapter 抽象，但各 CLI 的生命周期语义必须保留，不能将不同产品的判断逻辑混入一个通用解析器。

## 1. Adapter 接口

根据 P0 设计实现必要接口，例如：
- source_id()
- detect_installation()
- read_configuration()
- install_hooks()
- uninstall_hooks()
- hook_status()
- parse_hook_event()
- normalize_event()

接口以真实 Source 能力为准，不要求每个 Source 实现无意义的空方法。

## 2. 迁移顺序

第一批：
- Claude Code
- Codex
- Gemini CLI
- OpenCode

第二批：
- ZCode
- DeepSeek Harness
- Grok CLI
- Antigravity

第三批：
- Herdr 及原项目其他集成

## 3. 特殊行为

Claude：
- Stop Hook
- Transcript 上下文
- Session 过滤
- 子 Agent 过滤
- 工具调用周期判断
- 完整 Turn 判断

Codex：
- hooks.json
- task_complete
- request_user_input
- turn_id
- Fork Session
- Parent/Child Agent
- 多 Session 独立通知
- 旧版本兼容

Gemini：
- AfterAgent Hook
- 新旧 Hook 配置结构
- 旧配置迁移
- Hook 与 Watch 去重

OpenCode：
- 全局 Plugin
- session.status
- session.idle
- session.error

其他 Source 严格以原项目源码和 P0 Fixture 为准，不得臆造事件名称或 Payload。

## 4. Hook 安装器

要求：
- 不覆盖用户已有配置
- 保留其他第三方 Hook
- 支持安装、卸载、状态检查和预览
- 安装操作幂等
- 卸载只移除本项目注册内容
- 备份与原子写入
- 路径支持空格、非 ASCII 字符
- Windows/macOS/Linux 测试
- 命令使用 Rust 可执行文件，不依赖 Node.js
- 支持 Standalone 和 Daemon 配置

对 JSON、TOML、脚本或 Plugin 文件的修改必须遵循对应格式和原项目行为，不能用粗糙字符串替换破坏用户配置。

## 5. 测试

每个 Source 建立脱敏事件 Fixture。覆盖安装、卸载、状态、配置保留、事件解析、异常输入、重复事件、子任务过滤和并发 Session。

## 交付

- notify-sources
- Hook 安装器
- Source Adapter
- Hook 集成测试
- 跨平台配置测试
- `docs/migration/P2-acceptance-report.md`

报告列出每个 Source 的已实现事件、未实现事件、兼容性差异和测试证据。完成后停止，等待 Review。
