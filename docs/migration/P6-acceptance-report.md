# P6 验收报告

2026-12-03。桌面迁移基线为上游 v2.20.0 提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`。上游工作区只读。

## 交付与行为

- 复用上游 React 18、TypeScript、CSS、双语资源、图标与页面结构。启动、配置、连接和通知错误由类型化本地接口返回。 [全页面回归](P6-visual-regression.md)
- 配置保存以磁盘 revision 校验后合并，保留 CLI 同期修改和未知字段。桌面环境检查将新 .env 示例推荐到用户数据目录，仍按兼容优先级读取已有文件。
- Watch 使用 Daemon 租约，隐藏到托盘时继续运行。退出仅注销本窗口租约，Daemon 继续为 Hook、其他客户端及已入队任务服务。macOS GUI 通知使用独立的有界租约，Daemon 不可用时仍保留 Standalone 平台路径。 [桌面与 IPC](../architecture/desktop-integration.md)
- Rust CLI 用于打包后的 Hook 和 Daemon。React WebView 无 Shell、任意文件访问和进程执行 API。未带 Node 运行时、pkg 或旧 JS sidecar。Node 仅用于构建和验收。
- Windows 保留当前用户安装模式。macOS app/DMG 和 Linux AppImage/deb 构建入口及平台 CI 定义已提供。

## 实际验证

| 检查 | 结果 |
| --- | --- |
| Rust 格式和 Clippy、TypeScript 类型检查 | Windows 通过。 |
| Cargo 工作区与 Tauri 测试 | 核心工作区 78 项、桌面服务 6 项通过。包括配置冲突与备份、外部设置合并、Hook 安装及刷新、模拟 HTTP 投递、Daemon 不可用和 Watch 重新登记。 |
| 原生 Windows 包装验证 | 用便携 Release 运行。测试的 PATH 只含 Windows 系统目录。验证单实例、隐藏到托盘与恢复、静默重启、退出后只释放桌面租约，以及 Daemon 强制退出后恢复为一份 Watch 租约。用 Windows UI Automation 点击真实 WebView2 的通知测试按钮，模拟端收到 HTTP 投递。 [原生运行记录](../../artifacts/p6/native/results.json) |
| Chrome 自动化 | 共 23 张比较图。20 张常态与滚动截图、加载态与关闭弹窗逐像素相同。启动错误态差异 0.436%，来自迁移后描述配置故障的新文案。重试、主题切换、Watch 状态与配置同步通过。 [全页面回归](P6-visual-regression.md) |
| Windows 构建产物 | [NSIS x64 安装包](../../src-tauri/target/release/bundle/nsis/ai-cli-complete-notify_2.20.0_x64-setup.exe) · [便携目录](../../artifacts/p6/portable/x86_64-pc-windows-msvc/) |

原生运行在退出时出现 WebView2 的窗口类注销警告，测试进程仍以 0 退出。托盘菜单点击、登录触发和 OS 通知权限仍需按平台验收。

```text
npm run dist:portable
npm run test:desktop-native -- artifacts/p6/portable/x86_64-pc-windows-msvc
```

## 待确认

- macOS 和 Linux 原生安装及运行、macOS Dock 与通知权限实际交互、Linux 托盘服务和 WSL 回焦仍待对应环境验证。
- Windows 原生工作区点击依赖系统前台规则及已存在的匹配窗口。旧 WPF 提示的窗口外观改用 P4 原生 Toast 和 Shell 提示。本地模拟结果未覆盖真实通知点击与系统通知中心的最终显示。
- 安装包为本地未签名构建。未执行真实账户投递、系统登录触发及原安装覆盖升级。

本阶段停在人工 Review。
