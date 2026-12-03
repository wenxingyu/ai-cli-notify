# P0 验收报告

**审计基线** v2.20.0，`c881bcc0eac1bccc83fef05c6929ad959f1661c6`。审计日期 2026-12-03。原项目、Git 工作区与引用保持原状。交付包含文档、样本和基线测试，等待人工 Review。

## 已审计

| 范围 | 结果 |
| --- | --- |
| 原项目与来源 | 通过固定提交对照 README、CONTEXT、package.json、src、src-tauri、src-ui、tests，并核对根兼容脚本、配置示例、打包工具与修复历史。覆盖 Claude、Codex、Gemini、OpenCode、Herdr、ZCode、DeepSeek Harness、Grok CLI、Antigravity 共九个 Source |
| CLI、Hook、Watch | CLI 主命令和旧包装，全部 Hook 安装/卸载/状态/预览，DeepSeek Desktop mount，三种 Watch 来源，Codex SQLite/TUI fallback、多 Session、Fork、子 Agent、确认和跨路径去重均已记录 |
| 通知 | Webhook（Feishu/Lark、DingTalk、WeCom、Generic）、Telegram、SMTP、Gotify、桌面、声音。穿戴通过现有渠道。审计可选摘要、失败重试及平台回退 |
| 桌面与部署 | React 面板、窗口与托盘、自启动、静默启动、macOS Dock、双语主题、GitHub 更新检查、四个 Tauri invoke 和自定义事件、sidecar stdout 桥与发行脚本 |
| Rust 设计 | 六份架构文档，含 Crate Mermaid 图、事件和 Session 状态机、adapter、持久化、去重、错误和恢复、IPC、桌面与分阶段实施 |
| 性能 | 已定义原 CLI 冷/热、Watch 空闲、发现/读取、事件处理、多 Session 与 IPC 方法。源码 help/paths/config 各取得 100 项热启动样本，其余待测 |

### 验证记录

- 原版本全量共 333 项，301 通过、21 失败、11 跳过。控制运行确认 Claude onlyInteractive、Gemini 三项安装、Telegram TLS 与 DeepSeek logo 的环境差异。复查是对应场景证据，首轮汇总原样保留。[上游结果](upstream-test-results.txt) · [失败分类与复现说明](test-baseline.md)
- 新增兼容/集成用例共 7 项通过。覆盖 Hook 输出、配置默认和迁移、计时、Claude 工具周期、Codex 半行和截断、陈旧 mtime 下重新附加、Gemini 双路径同回合、多通道并发。[P0 运行记录](p0-test-results.txt)
- 原 suite 有 Fork、多 Session、子 Agent、Codex Hook/Watch claim 竞争、恢复及 Webhook 503 重试断言。React Vite 生产构建成功；平台相关测试报告分别标记真实运行、测试替身和源码结构断言。[测试基线](test-baseline.md)

## 尚未确认

- macOS Desktop 真机挂载、正在运行的软件保护、权限和卸载，Herdr 的真 POSIX 安装/运行，WSL 的 Windows PowerShell 回退，Windows/macOS 的托盘/点击回焦和安装产物。首轮相应失败/跳过与待验证用例详见 V04、V10–V12、V14。
- Watch 的真实 SQLite/WAL 日志与后端切换，文件事件丢失/溢出、等大小同名替换、UTF-8/CRLF 跨读块、掉线后补读。W-REATTACH 证明旧轮询能发现已逐出的增长文件，Rust 文件事件回退需要额外故障注入。详见 V06–V08。
- 真实来源组合、生产 Webhook/SMTP/系统通知、部分成功后回放、各平台下的长时间行为和性能。详见 V09、V13、V15。[待验证用例](test-baseline.md#待验证用例)

## 迁移风险

| 风险 | 审计依据与 Review 问题 |
| --- | --- |
| 原 CLI 文档与行为偏差 | Claude quiet 链路、legacy bool truthiness、Hook/stdout、仅部分 target JSON、Tauri 与 Node 的读取行为需差分。先决定哪些是兼容要求，哪些可版本化修正 |
| Session / 去重语义 | Codex 的明确 claim 与通用短文本 fingerprint 并存。Fork bootstrap、请求 ACK、单次部分成功、跨进程失败和租约接管都有复现样本。Gemini 内容+basename 与 Herdr 双接入仍有潜在冲突/重复 |
| Watch identity 与资源 | 原实现路径/mtime/大小为主，Codex 新增 growth 追踪，Linux/macOS 的事件与 Windows/WSL 文件行为不同。等大小换代、增量读错、真 SQLite/WAL 使用明确验收门槛 |
| 配置与安装兼容 | v2 深合并和 CLI 顶层浅 patch 并存；legacy 手工迁移、ENV 顺序、UTF-16、Hook ownership、host trust、Windows quoting 与 macOS profile 不能由通用 Serde 读写替代 |
| 渠道恢复 | HTTP 服务确认与本地提交之间有重复窗口。原 Webhook 同渠道 URL 用顺序发送，任一个渠道成功即提交 claim。Rust per-target 状态与新重试策略需在兼容模式验证 |
| 桌面进程生命周期 | 原 Watch 随 Tauri sidecar，macOS stdout route 依赖持有 UI 读者。daemon 分离后需决定关窗、托盘、重连和 native 送达确认边界 |
| 性能比较 | Node 源码进程、pkg 二进制、macOS 脚本包装和 daemon client 性能应分别列出。先验证相同通知集合，再比较延迟和资源 |

## 交付索引

- [功能矩阵](feature-matrix.md) · [兼容矩阵](compatibility.md) · [配置 Schema](settings.schema.json) · [原始入口与文件清单](source-inventory.md)
- [测试基线](test-baseline.md) · [测试样本](../../tests/fixtures/README.md) · [兼容测试](../../tests/compatibility/cli.test.cjs) · [集成测试](../../tests/integration/upstream-engine.test.cjs)
- [概要、Crate 图与实施阶段](../architecture/overview.md) · [Core](../architecture/core-engine.md) · [Watch](../architecture/watch-engine.md) · [通知](../architecture/notification.md) · [IPC](../architecture/daemon-ipc.md) · [桌面](../architecture/desktop-integration.md)
- [性能基准](performance-baseline.md)

P0 交付完成，等待人工 Review。
