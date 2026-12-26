# 桌面集成

P6 复用了上游 v2.20.0 的 React 18 页面、TypeScript 类型、CSS、双语文件与图片素材。原仓库按 ISC 许可保留版权与许可说明，Source 商标素材附原有归属。Tauri 2 继续使用原应用标识 `com.aicli.complete.notify` 和主窗口尺寸。

## 进程与权限

```mermaid
flowchart LR
  UI["React 主窗口"] -->|"类型化 invoke / 本地事件"| App["Tauri Desktop Service"]
  App --> Config["notify-config / notify-sources"]
  App --> Core["notify-core / notify-channels"]
  App -->|"版本化本地 IPC"| Daemon["notify-daemon"]
  Daemon --> Watch["notify-watch"]
  Package["发行包"] --> Runtime["ai-reminder Rust 可执行文件"]
  Runtime --> Daemon
```

WebView 使用本地页面的 CSP 和仅限 main 的 Tauri capability。注册命令校验窗口标签。文件打开只接受配置目录、最近 Watch 日志及已知 Source 的设置文件类型。外链经 HTTPS GitHub 项目路径白名单校验。对话框和系统通知通过原生插件。WebView 没有 Shell 执行、文件系统或进程控制权限。 [Tauri 权限模型](https://v2.tauri.app/security/capabilities/)

`ai-reminder` 随包安装到桌面可执行文件同级，供 Hook 和 Daemon 使用。桌面设置、Hook 检查和编辑、测试投递直接调用 Rust 模块。仅 Watch 生命周期通过现有 Daemon 协议管理，Runtime 启动路径固定。Node 只用于 Vite、Tauri 构建 CLI、打包辅助和浏览器验证。 [Tauri 原生二进制打包](https://v2.tauri.app/develop/sidecar/)

## 命令和事件

| 界面能力 | Tauri 接口 |
| --- | --- |
| 配置 | `desktop_config_read` 返回快照与磁盘 revision。`desktop_config_patch` 在文件锁内校验 revision 后递归合并，保留现有字段与备份。冲突返回最新快照，UI 只重新提交本地修改的字段。 |
| 路径与环境 | `desktop_paths`、`desktop_env_status`、`desktop_open`。可生成原 .env 示例，打开配置目录、日志和 Hook 文件。 |
| Hook、DeepSeek、Herdr | `desktop_hook_status`、`desktop_hook_action`、`desktop_hook_preview`。Source 和动作是枚举。 |
| Watch | `desktop_watch_start`、`desktop_watch_stop`。React 接收 `desktop-watch-status`；最近日志限量读取，UI 保持 500 行缓冲及清屏按钮。 |
| 渠道与模型 | `desktop_notification_test`、`desktop_telegram_check`、`desktop_summary_test`。沿用 P4 类型和结果。 |
| 平台 | 原 `get_startup_status`、`set_autostart_enabled`、`hide_to_tray`、`set_dock_hidden`。新增 `desktop_reveal`、`desktop_quit`。 |
| 原生通知 | `desktop_notifications_ready` 和 `desktop-platform-notice`。macOS 的已注册桌面租约接收结构化通知并调用系统通知插件，权限提示由系统决定。 |

`app-close-requested` 保留原弹窗的取消、托盘隐藏和退出动作。`desktop-config-changed` 使窗口在 CLI 修改配置后刷新，事件内容仅包含 revision。外部更新检验失败时，仍可重试读取和保留本地待保存输入。

## 生命周期与回退

启动读取 silent-start 与 Dock 设置。Tauri 原生托盘提供 Show/Quit。二次启动只唤醒现有应用。停用 Watch 或退出桌面释放自己的 Watch 租约，Daemon 继续处理已入队事件及其他客户端，因此同一 profile 仍只有一套 Watch 后端。关闭到托盘保留租约。Daemon 中断时恢复连接或重启服务并重新登记，面板使用原日志区域反映状态。

Windows 统一使用桌面卡片。卡片由同可执行文件的 `--internal-desktop-popup` 内部模式渲染，消息带 `protocol` 版本号；其他调用方优先在同目录解析 `ai-reminder.exe`/`ai-cli-notify.exe` 作为宿主，未知版本或宿主失败时回退自身尝试。卡片标题优先显示任务名称，Claude 卡片副标题显示会话标题与完成/失败状态，操作按钮按文字自适应宽度并使用低强调样式。启用“返回工作区”时，卡片按配置匹配现有编辑器或终端窗口。用户点击按钮后才请求前台切换或最大化。macOS 有效桌面租约接管 GUI 通知，租约失效或队列满时由系统路径处理。Standalone Hook 与 Daemon 保留既有跨路径去重。

## 构建与验证

```text
npm ci
npm run dev
npm run dist:portable
npm run dist:windows
npm run dist:mac
npm run dist:linux
```

Windows 支持 NSIS current-user 安装包及便携目录。macOS 支持 app/DMG，通用包可用 `npm run build:desktop -- --target universal-apple-darwin --bundles app,dmg`。Linux 支持 AppImage 与 deb。Tauri 依赖单独锁定，核心 workspace 的 CLI 构建不需要 WebView SDK；升级核心 crate 依赖后需同步 `src-tauri/Cargo.lock`（`cargo check --manifest-path src-tauri/Cargo.toml` 会按需更新）。苹果和 Linux 真机所需的构建与运行验证范围见 [P6 验收报告](../migration/P6-acceptance-report.md)。
