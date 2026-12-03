# 测试基线

基线提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`，原包 v2.20.0。原 suite 来自 `tests/*.test.js`，其余 `update-ui.html/tsx` 是交互 fixture。P0 新增的 JavaScript 测试直接调用原入口，给未来 Rust 对照输入与输出。它们没有引入迁移实现。

## 已运行证据

Windows 宿主 build 26200、Node v24.16.0、npm 11.13.0。测试和依赖安装在 `git archive` 生成的临时副本，HOME、USERPROFILE、APPDATA、应用数据根均重定向。`npm ci --ignore-scripts --no-audit --no-fund` 成功。首轮 `node --test --test-reporter tap tests/*.test.js` 返回 1，333 项中 301 通过、21 失败、11 跳过、0 cancelled。完整案例状态索引见 [upstream-test-results.txt](upstream-test-results.txt)。

`npm run build:ui` 返回 0，Vite 6.4.1 生成前端产物。Browserslist 数据过旧及 sidecar 同时被静态/动态 import 的提示仍存在。本次只验证前端生产构建。

| 分组 | 首轮结果与已复查证据 |
| --- | --- |
| Claude Hook（1 失败） | 首轮 onlyInteractive 配置反转不生效。用测试自己的 temp home 选配置，清除全局 APPDATA/应用数据目录覆盖后，Claude 与 Telegram 共 7 项通过。 |
| DeepSeek Desktop（4 失败） | OS shim 返回 running 检测失败 3 项（实际 install_failed），可执行位探测 1 项（实际 true）。这些断言使用模拟 macOS，需在实际 macOS 再跑。 |
| DeepSeek UI 资产（1 失败） | SHA-1 与提交 blob 不同，Windows 原工作树与首次 archive 都为转换后字节。只在临时副本换回关闭 autocrlf 的原始 blob 后，原 logo 断言通过。 |
| ENV setup（1 失败） | 模拟 packaged macOS env 的期望路径与实际 Node exe 旁的推荐路径不同。需在 macOS 和隔离 ENV 条件确认。 |
| Gemini 安装（三项失败） | suite 子进程仅覆盖 HOME，Windows 上 os.homedir 读 USERPROFILE，可导致其测试读取与写入不同 sandbox。在子进程使用 HOME 优先的诊断 preload 后，原三项均通过。同一结论需在真实 POSIX 运行中复核。 |
| Herdr 安装（9 失败） | POSIX 可执行替身在 Windows 有 ENOENT/not_found 多项，连带安装/状态/启用/卸载。需要真实 POSIX 环境。 |
| Telegram integration（1 失败） | 首轮本地 TLS fixture 缺 PATH OpenSSL。使用 Git for Windows 现有的 OpenSSL 并调整隔离环境后，定向复查通过。 |
| WSL（1 失败） | Windows 宿主的模拟 WSL PowerShell 断言失败。当前无 WSL distro；真 WSL 完成路径待验。 |

跳过包括 POSIX quoting/symlink、macOS DeepSeek 注册保护、特定 OS 原生提醒及 Tauri Perl 启动分支。一个另设 `--test-timeout=70000` 的复跑在 Antigravity 嵌套测试记录超时，未作为完整 suite 覆盖。样本证据保留实际通过与失败，初步原因属于归因假设时保留 Review 状态。

## 测试用例分类

文件简写对应 `tests/<name>.test.js`。运行观察见上表，源码结构断言与注入测试的范围各自列清。

| 类别 | 上游测试文件 | 证明范围 |
| --- | --- | --- |
| Claude | claude-sdk-session-filter | Hook/Watch SDK 筛选、交互 opt-out、工具周期、UI 开关 |
| Codex Hook | codex-hook-cli、codex-hook-context、codex-hook-install | stdout、时长、独立 Session/Turn、subagent/guardian、goal/transcript、安装所有权 |
| Codex Watch | watch-codex-multi-session、watch-codex-async-lifecycle、watch-codex-growing-session、watch-codex-tui-failure | task_complete 补正文、同 cwd 独立、三种 Fork、子 Agent、显式输入、陈旧 mtime、失败分类 |
| 跨路径与持久化 | codex-engine-claim、codex-notification-claim、engine-hybrid-routing、notification-delivery-recovery | Hook/Watch race、全失败接管、Windows rename 竞争、崩溃/lease、模式和失败诊断 |
| Gemini | gemini-hook-install、gemini-hook-stdout、watch-gemini-content-reset | flat→nested、stdout JSON、Watch 用户/文件切换；engine-hybrid-routing 验证跨 cwd key |
| OpenCode / Herdr | opencode-hook、herdr-hook-install、herdr-hook-context、herdr-gotify-title | ESM 插件输入输出、空闲与错误；Herdr 探测/桥/状态、标题和 UI |
| ZCode | zcode-hook-install、zcode-hook-context、zcode-engine-routing | process argv、保留他人 Hook、Session scope、阈值与纯 Hook 路由 |
| DeepSeek | deepseek-desktop、deepseek-hook-cli、deepseek-hook-context、deepseek-plugin、deepseek-plugin-install、deepseek-ui、deepseek-webhook | 原生 observer、并发、无回复、仅完整成功回合、安装/注册/移除保护、UI 与路由 |
| Grok / Antigravity | grok-hook-cli、grok-hook-install、antigravity-hook-cli、antigravity-hook-install | 计时、阈值、stdout、并发、兼容共存、平台 quote、配置保护 |
| 路径 / 配置 | bootstrap-env、env-setup、config-summary-timeout、cli-open-watch-log | ENV precedence、模板、加载迁移、轻量路径、Windows 文本打开 |
| 投递与摘要 | gotify-notification、telegram-notification、telegram-cli-integration、webhook-feishu-card、webhook-local-images、webhook-output-options、webhook-source-routing、summary-test-cli、summary-ui-copy、engine-summary-diagnostics | 本地 HTTP/mock、TLS/proxy/格式失败、卡片 logo、内容回退、诊断脱敏 |
| 系统边界 | macos-dock-hide、macos-native-notification、wsl-desktop-notification、sound-mac、tray-hide-source、tauri-build-env | 源码结构、通知标记以及测试替身。真机权限/启动/打包待验 |
| React | about-project-ui、channel-layout、theme、update-check；update-ui HTML/TSX | 源码/脚本断言、主题持久化、模拟 GitHub 状态；人工 UI fixture |

## 可复现运行

在 PowerShell 中从新工程运行。`git archive` 仅取固定提交，准备独立可写副本后运行依赖安装。普通套件保留原 tests 代码。提前配置 Git for Windows OpenSSL 或平台 OpenSSL 可执行文件，核对 Windows HOME 语义；差异重跑另存结果。

```powershell
$old = (Resolve-Path ..\ai-cli-complete-notify).Path
$scratch = Join-Path ([IO.Path]::GetTempPath()) ("notify-p0-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $scratch | Out-Null
$zip = Join-Path $scratch "source.zip"
git -C $old -c core.autocrlf=false archive --format=zip -o $zip c881bcc0eac1bccc83fef05c6929ad959f1661c6
$env:P0_UPSTREAM_DIR = Join-Path $scratch "source"
Expand-Archive -LiteralPath $zip -DestinationPath $env:P0_UPSTREAM_DIR
Push-Location $env:P0_UPSTREAM_DIR
npm ci --ignore-scripts --no-audit --no-fund
Pop-Location
node --test --test-reporter=tap tests/compatibility/cli.test.cjs tests/integration/upstream-engine.test.cjs
```

全量上游独立 shell 中设置 `HOME`、`USERPROFILE` 与 `APPDATA` 为临时目录，`AI_CLI_COMPLETE_NOTIFY_DATA_DIR` 为其子目录，`AI_CLI_COMPLETE_NOTIFY_ENV_PATH` 设为隔离路径；移除继承的通知、摘要和代理凭据。然后在 archive 根运行 `node --test --test-reporter=tap tests/*.test.js`。需使用相同人工 Review 版本，对比 exit、环境与平台，避免把平台跳过当通过。

## P0 自有用例与样本

最终运行 7 项全部通过，无跳过或取消。见 [p0-test-results.txt](p0-test-results.txt)。

| ID | 样本、激励 | 对照断言 |
| --- | --- | --- |
| CLI-01 | paths、未知命令、六种受约束 Hook 源，Gemini fixture | 退出、字段、stderr、空或精准 JSON stdout |
| CLI-02 | default、legacy、UTF-16LE、config patch、start/stop | 原设置与迁移、浅 merge、阈值、计时消费 |
| W-CLAUDE | user/tool_use/tool_result/final JSONL | 工具循环期间 0；最终一次且内容来自 final |
| W-JSONL | Codex task_complete JSONL，半行后补齐，随后收到截短再写入 | 半行期间 0；两次可用 completion 各一条 |
| W-REATTACH | Codex A 被 B 顶出，A 写入后恢复原 mtime | 定时发现 A 再附加、catch-up 一次 |
| W-GEMINI | AfterAgent context + 真 Watch snapshot，cwd 不同 | Hook 成功，Watch 记录 duplicate，只收一次 |
| I-DELIVERY | 本地 webhook+Gotify 同时到达才释放 HTTP 回复 | 双渠道并发到达且结果均成功 |
| W-CODEX | 原多 Session、Fork 与子 Agent suite；本仓库另有简化 replay plan | 上游对照通过，新 adapter driver 留待 Rust 实施 |

## 待验证用例

下表是测试计划和断言规范，当前只记录已观察到的其它覆盖。用隔离数据、虚拟或人工控制平台，在首个实现阶段前确认原行为并记录结果。

| ID | 前置及操作 | 应记录结果 |
| --- | --- | --- |
| V01 | CLI 子命令逐个参数，空 flag、别名、未知键、Unicode；Windows portable 与 macOS launcher | exit/字节 stdout/stderr，确认换行与编码 |
| V02 | 同 cwd 并发 start/stop；run 子进程带空格、引号、非零、信号和不存在情况 | 覆盖时长竞态、stdout/退出代理、旧阶段可接受差异 |
| V03 | 启跨午夜 Watch、用过期文件、quiet、发 SIGTERM，检查提醒状态 | 本地时间、磁盘行、保留期、flush 边界和 stdout |
| V04 | 各 Source 双版本真客户端或应用，安装→状态→真实 Hook→卸载并保留用户自定义 | argv、编码、原生权限/信任、Hook 回包及实际触发 |
| V05 | root scripts 与 wizard，模拟输入和本地 sink | 历史开关、向导合并保留、通知与退出 |
| V06 | 引入具有最新 logs DB/WAL 的 Codex 实例，运行 auto/强制后端、真实写入并轮转 | completion/error/goal/confirm 与旧 JSONL 区别、后端选择 |
| V07 | 文件事件故意丢失/溢出，目录消失后恢复，原子同路径同大小替换 | 旧版没有 OS 订阅，用定时扫描作对照。Rust reconcile 后恢复、换代不发历史，不出现漏报/重复 |
| V08 | 文件再附加、跨两次读的 UTF-8、CRLF、malformed、截断时未消费尾行、读错重开 | W-JSONL/W-REATTACH 覆盖常见半行/截断及重新附加。追加边界和同名替换需扩大 fixture |
| V09 | 本地 SMTP 测 host/from/TLS/auth、临时/永久失败与超时 | wire 内容、失败隔离、恢复范围 |
| V10 | Windows/WSL/macOS 真平台，Focus、TTS、自定义声、Notify 权限、穿戴转发 | 呈现、点击回到 Workspace、托盘与通知关闭、失败结果 |
| V11 | React+Tauri 真机各面板、主题/语言、启动模式、失败、Watch 生命周期 | UI 可观察状态、正确 IPC/backpressure、订阅恢复 |
| V12 | Windows portable/installer、macOS arm64/x64 app/DMG 上安装/升级/回退 | 老 Hook、配置和权限链接继续工作，打包路径/资源可用 |
| V13 | 多 URL partial success、网络中断、请求超时、429，成功 peer 与失败 peer | 原 webhook 会对 429/5xx 补发，需测非 HTTP 中断及并行/顺序差分。得到 per-destination 结果和允许重试范围 |
| V14 | real DeepSeek Desktop profile、手动、运行中、不可执行、未注册/部分注册；POSIX Herdr 及 Antigravity | 三类实际平台执行与配置所有权，timeout 和错误码 |
| V15 | 真 Claude+Codex+Gemini 同时 Watch 与 Hook、同文本不同 Session、大 transcript、多进程 | 归一键、等待者接管、候选优先级及性能 oracle |

## 历史回归关注

| 证据 | 要保留的修复 |
| --- | --- |
| `c05879d / 49f6530` | Claude 工具子任务/工具结果不结束回合 |
| `d47c0ec / 32637f1 / 97eac19 / 3359ed9 / f424e3a` | Codex 跨 Session 隔离、子 Agent/guardian、Fork 历史 |
| `6311ce4 / c30ddab / 8702327` | Codex goal 狀态、完整结果文本、异步 ACK 和 scoped rollback |
| `128873f / c2f0353 / ef3d72d` | Windows rename contention、停滞 mtime、确认/Feishu/log opener |
| `fe72340 / 1da48b0 / 397e9ce / d58b8d3 / 3a935d5` | 混合模式 Watch fallback、Gemini Hook迁移、跨 cwd 和旧文本清除 |
| `d094d9b / 731f761 / 10d11be / 5c3b4a2` | Gotify、来源 Webhook 路由、摘要 fallback 与渠道诊断、Telegram 认证 |
| `47c7b1e / 4c43a1c / 11e6217 / 2415eca` | Dock 主线程、Herdr 离线重连与 GUI PATH、WSL Windows 通知 |
| `bb6e6cb / 7089cc1 / 147ffeb / becbc27` | ZCode、Codex Hook、DeepSeek、Grok/Antigravity 与 Quick Start |
