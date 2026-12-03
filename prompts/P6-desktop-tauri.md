# P6：Tauri 2 + React 桌面端接入 Rust Runtime

## 目标

保留原项目 React 18 + TypeScript + Tauri 2 的 UI/UX。移除 Node.js Sidecar，桌面应用通过 Rust 后端直接调用 Core 或通过 IPC 管理 Daemon。

## 1. UI 复用

以原项目 UI 为 UX 基线，审计并保留全部实际存在的页面、设置和交互，例如 Sources、Channels、Hooks、Watch、Sound、Summary、Advanced、Test、Third-party、About、Sidebar、国际化和主题。

以源码实际页面为准，不要仅按上述示例臆造页面。不得以功能精简为理由删除设置。

## 2. Rust 后端

迁移原 Tauri 命令和事件，包括配置读写、Hook 安装状态/安装/卸载、Watch 状态、通道测试、Summary 测试、环境状态、路径查询、自动启动、托盘、关闭行为和系统通知。

建立统一 Desktop Service，避免 UI 直接操作文件系统或随意启动进程。所有命令需有类型化参数、结构化错误和权限边界。

## 3. Sidecar 移除

清理 Node.js Sidecar、pkg 打包流程、Node 运行时依赖、Node 启动脚本和 Node 版本构建逻辑。Tauri 管理 Rust CLI/Daemon，复用同一套 Core。最终产物不得暗中依赖 Node 才能完成核心通知。

## 4. UX 回归

使用 Chrome DevTools 或等效自动化浏览器能力，对比原 UI 与迁移后 UI。

逐页面比较布局、间距、字体、颜色、交互、滚动、响应式、弹窗、加载和错误状态。输出截图对比、页面清单和差异报告。不能仅凭人工目测宣布一致。

## 5. 生命周期

保留并验证系统托盘、自动启动、单实例、静默启动、关闭到托盘、恢复窗口、macOS Dock 策略和通知权限处理。

避免 UI 和 Daemon 创建重复 Watcher 或重复通知。桌面退出时明确 Daemon 是继续运行还是退出，行为需兼容原配置。

## 6. 测试

覆盖配置双向同步、UI/Daemon 状态同步、Hook 状态刷新、通道测试、托盘生命周期、单实例、应用重启和 Daemon 不可用时的恢复。

## 交付

- 完整 Tauri 桌面应用
- 原 React UX
- Node Sidecar 完全移除
- 全页面回归报告
- 多平台构建脚本
- `docs/migration/P6-acceptance-report.md`

完成后停止，等待 Review。
