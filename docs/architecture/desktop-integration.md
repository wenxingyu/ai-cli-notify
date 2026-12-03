# 桌面集成

保留 Tauri 窗口和 React 内容及交互。桌面依赖本地 daemon client，CLI façade 继续服务既有脚本和 Hook。初期可用相同 `binaries/ai-reminder` 名称做差分，后续由受控 Tauri 代理替换 sidecar 进程调用。四个旧 invoke 命令、`app-close-requested`、旧 Hook/路径/config JSON 条件字段按[协议矩阵](../migration/compatibility.md)作兼容对照。

- 启动：读取语言、主题、Quick Start、本地设置和 autostart 状态。展示等待/失败状态；运行中 daemon 单实例，自启动由平台服务约定和桌面 silent-start 分开验证。
- 窗口：原生托盘、Show/Quit、单实例恢复、关闭三态和 macOS Dock 隐藏均由 Tauri 负责。暗色/系统主题、i18n、文件选择和打开、相对布局由当前 UI 保留。
- 配置：每编辑使用快照 revision，错误显示旧分支可识别字段。支持浏览/清空 Watch 界面缓冲、读取最新磁盘日志、启动/停止以及退出后按兼容行为决定是否保留 Watch。daemon 退出与单独关窗分开设计，人工确认差异。
- 通知：从 daemon 订阅结构化桌面事件，明确 permission 和确认语义。macOS 保留 native API 与外部 Hook 的 fallback；WSL 保留对 Windows 的平台适配。Windows 回到工作区保留 VS Code / terminal 自动或指定分支。
- 发行：复核 Windows portable/installer、arm64/x64 macOS app/DMG、数据目录和启动参数；保留升级路径与旧 Hook 命令跳转。版本检查继续用稳定 release 数据、仅提示并开链接。签名、最低系统版本、原生权限和平台 packaging 需实际产物验收。

UI 测试类型包含源码断言、组件 fixture、bundle 构建和真 OS GUI，记录时分别标记。
