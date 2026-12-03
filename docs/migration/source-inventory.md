# 原项目审计索引

固定 Git 提交为 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`，package 为 2.20.0。主 README 提供用户入口和发布历史，CONTEXT 供术语对照。CONTEXT 的 Source 示例早于本次基线。运行代码列出八种主 Source 和 Herdr。仓库工作树和 archive 的原始资产字节可能受 Git 换行设置影响。

| 审计区块 | 入口 | 矩阵 |
| --- | --- | --- |
| 使用、发布和历史 | README.md、CONTEXT.md、package.json、config.example.json、.env.example、根脚本与 tools | C01–C16 / D10 |
| 核心行为 | src 下 CLI、配置、时序、Source、Watch、通知与平台辅助 | C01–C16 / S01–S16 / N01–N11 |
| Native desktop | src-tauri 的 Rust、清单、capabilities、打包配置和图标 | D01–D10 |
| React desktop | src-ui 的 App、hooks、lib、面板、i18n、布局和资源 | D01–D10 |
| 上游测试 | tests 下所有 node:test 文件和 UI fixture，按断言职责归类 | [测试基线](test-baseline.md) |

## 固定提交文件列表

资产、样式、锁文件、声明文件用于确认打包或界面依赖，生命周期规则以代码与测试为准。

### 项目入口（3）

- `CONTEXT.md`
- `README.md`
- `package.json`

### CLI 与引擎（37）

- `src/antigravity-hook-config.js`
- `src/antigravity-hook.js`
- `src/args.js`
- `src/bootstrap.js`
- `src/cli.js`
- `src/codex-hook.js`
- `src/codex-notification-claim.js`
- `src/config.js`
- `src/deepseek-desktop.js`
- `src/deepseek-hook.js`
- `src/deepseek-plugin.js`
- `src/default-config.js`
- `src/engine.js`
- `src/env-setup.js`
- `src/focus.js`
- `src/format.js`
- `src/grok-hook-config.js`
- `src/grok-hook.js`
- `src/hook-context.js`
- `src/hook-reminder.js`
- `src/hooks-stdin.js`
- `src/hooks.js`
- `src/legacy-config.js`
- `src/notifiers/desktop.js`
- `src/notifiers/email.js`
- `src/notifiers/feishu.js`
- `src/notifiers/gotify.js`
- `src/notifiers/sound.js`
- `src/notifiers/telegram.js`
- `src/notifiers/webhook.js`
- `src/paths.js`
- `src/project-name.js`
- `src/state.js`
- `src/summary.js`
- `src/watch-log.js`
- `src/watch.js`
- `src/zcode-timing.js`

### 桌面原生（14）

- `src-tauri/Cargo.lock`
- `src-tauri/Cargo.toml`
- `src-tauri/build.rs`
- `src-tauri/capabilities/default.json`
- `src-tauri/icons/128x128.png`
- `src-tauri/icons/128x128@2x.png`
- `src-tauri/icons/32x32.png`
- `src-tauri/icons/icon.icns`
- `src-tauri/icons/icon.ico`
- `src-tauri/icons/icon.png`
- `src-tauri/src/lib.rs`
- `src-tauri/src/main.rs`
- `src-tauri/tauri.conf.json`
- `src-tauri/tauri.macos.conf.json`

### 桌面界面（50）

- `src-ui/App.tsx`
- `src-ui/assets/author/alipay-reward.jpg`
- `src-ui/assets/author/wechat-contact.jpg`
- `src-ui/assets/author/wechat-pay-reward.jpg`
- `src-ui/assets/sources/LICENSE`
- `src-ui/assets/sources/README.md`
- `src-ui/assets/sources/antigravity-color.svg`
- `src-ui/assets/sources/claude-color.svg`
- `src-ui/assets/sources/codex.png`
- `src-ui/assets/sources/deepseek-LICENSE`
- `src-ui/assets/sources/deepseek.svg`
- `src-ui/assets/sources/gemini-color.svg`
- `src-ui/assets/sources/grok.svg`
- `src-ui/assets/sources/opencode.svg`
- `src-ui/assets/sources/zcode.png`
- `src-ui/components/AboutProjectPanel.tsx`
- `src-ui/components/AdvancedPanel.tsx`
- `src-ui/components/ChannelsPanel.tsx`
- `src-ui/components/CloseDialog.tsx`
- `src-ui/components/HooksPanel.tsx`
- `src-ui/components/QuickStartCard.tsx`
- `src-ui/components/Sidebar.tsx`
- `src-ui/components/SoundPanel.tsx`
- `src-ui/components/SourcesPanel.tsx`
- `src-ui/components/SummaryPanel.tsx`
- `src-ui/components/TestPanel.tsx`
- `src-ui/components/ThemeSelector.tsx`
- `src-ui/components/ThirdPartyPanel.tsx`
- `src-ui/components/WatchPanel.tsx`
- `src-ui/components/ui/GitHubLogo.tsx`
- `src-ui/components/ui/Panel.tsx`
- `src-ui/components/ui/SourceLogo.tsx`
- `src-ui/components/ui/Switch.tsx`
- `src-ui/hooks/useConfig.ts`
- `src-ui/hooks/useHooks.ts`
- `src-ui/hooks/useUpdateCheck.ts`
- `src-ui/hooks/useWatch.ts`
- `src-ui/i18n/en.json`
- `src-ui/i18n/index.ts`
- `src-ui/i18n/zh-CN.json`
- `src-ui/lib/native-notification.ts`
- `src-ui/lib/sidecar.ts`
- `src-ui/lib/startup.ts`
- `src-ui/lib/theme.ts`
- `src-ui/lib/types.ts`
- `src-ui/lib/update-check.mts`
- `src-ui/lib/window.ts`
- `src-ui/main.tsx`
- `src-ui/styles/globals.css`
- `src-ui/vite-env.d.ts`

### 测试与交互 fixture（59）

- `tests/about-project-ui.test.js`
- `tests/antigravity-hook-cli.test.js`
- `tests/antigravity-hook-install.test.js`
- `tests/bootstrap-env.test.js`
- `tests/channel-layout.test.js`
- `tests/claude-sdk-session-filter.test.js`
- `tests/cli-open-watch-log.test.js`
- `tests/codex-engine-claim.test.js`
- `tests/codex-hook-cli.test.js`
- `tests/codex-hook-context.test.js`
- `tests/codex-hook-install.test.js`
- `tests/codex-notification-claim.test.js`
- `tests/config-summary-timeout.test.js`
- `tests/deepseek-desktop.test.js`
- `tests/deepseek-hook-cli.test.js`
- `tests/deepseek-hook-context.test.js`
- `tests/deepseek-plugin-install.test.js`
- `tests/deepseek-plugin.test.js`
- `tests/deepseek-ui.test.js`
- `tests/deepseek-webhook.test.js`
- `tests/engine-hybrid-routing.test.js`
- `tests/engine-summary-diagnostics.test.js`
- `tests/env-setup.test.js`
- `tests/gemini-hook-install.test.js`
- `tests/gemini-hook-stdout.test.js`
- `tests/gotify-notification.test.js`
- `tests/grok-hook-cli.test.js`
- `tests/grok-hook-install.test.js`
- `tests/herdr-gotify-title.test.js`
- `tests/herdr-hook-context.test.js`
- `tests/herdr-hook-install.test.js`
- `tests/macos-dock-hide.test.js`
- `tests/macos-native-notification.test.js`
- `tests/notification-delivery-recovery.test.js`
- `tests/opencode-hook.test.js`
- `tests/sound-mac.test.js`
- `tests/summary-test-cli.test.js`
- `tests/summary-ui-copy.test.js`
- `tests/tauri-build-env.test.js`
- `tests/telegram-cli-integration.test.js`
- `tests/telegram-notification.test.js`
- `tests/theme.test.js`
- `tests/tray-hide-source.test.js`
- `tests/update-check.test.js`
- `tests/update-ui.html`
- `tests/update-ui.tsx`
- `tests/watch-codex-async-lifecycle.test.js`
- `tests/watch-codex-growing-session.test.js`
- `tests/watch-codex-multi-session.test.js`
- `tests/watch-codex-tui-failure.test.js`
- `tests/watch-gemini-content-reset.test.js`
- `tests/webhook-feishu-card.test.js`
- `tests/webhook-local-images.test.js`
- `tests/webhook-output-options.test.js`
- `tests/webhook-source-routing.test.js`
- `tests/wsl-desktop-notification.test.js`
- `tests/zcode-engine-routing.test.js`
- `tests/zcode-hook-context.test.js`
- `tests/zcode-hook-install.test.js`
