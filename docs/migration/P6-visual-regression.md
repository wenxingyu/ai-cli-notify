# P6 全页面视觉与交互回归

原 UI 来自 v2.20.0 锁定提交 `c881bcc0eac1bccc83fef05c6929ad959f1661c6`。验证脚本将上游页面和前端构建文件复制到临时目录。Vite 分别编译两份页面。Playwright 使用同一 Windows Chrome、同一设备像素比例、相同假配置和时钟。原始 UI 使用旧命令回执夹具，迁移 UI 使用类型化接口夹具。真实 WebView2 和 Daemon 验证单独记录在验收报告。

每张对比图从左到右为上游、P6、像素差异。按 RGB 通道逐像素比较。浏览器记录主容器、导航和标题的坐标、尺寸、字体、颜色、背景、间距、内边距和滚动范围。使用英文深色 1280×860 与中文浅色 1040×720 两组视口。中文场景展开摘要、自定义声音及焦点设置。

Chrome `158.0.8127.107`。两组视口共 20 张页面和滚动对比，RGB 差异均为 0，记录的样式、几何和滚动范围一致。

| 页面 | 子区与交互 | 1280×860 英文深色 | 1040×720 中文浅色 |
| --- | --- | --- | --- |
| 快速入门 | 初次引导、导航、关闭引导 | [对比](../../artifacts/p6/browser/desktop-dark-en-guide.png) | [对比](../../artifacts/p6/browser/minimum-light-zh-guide.png) |
| 通知 | 六渠道、声音、音频选择入口 | [上方](../../artifacts/p6/browser/desktop-dark-en-notifications.png) · [滚动到底](../../artifacts/p6/browser/desktop-dark-en-notifications-bottom.png) | [上方](../../artifacts/p6/browser/minimum-light-zh-notifications.png) · [滚动到底](../../artifacts/p6/browser/minimum-light-zh-notifications-bottom.png) |
| 来源 | 八个主 Source、阈值及渠道 | [对比](../../artifacts/p6/browser/desktop-dark-en-sources.png) | [对比](../../artifacts/p6/browser/minimum-light-zh-sources.png) |
| 集成 | Hooks、Watch、测试、Telegram 检查 | [上方](../../artifacts/p6/browser/desktop-dark-en-integrations.png) · [滚动到底](../../artifacts/p6/browser/desktop-dark-en-integrations-bottom.png) | [上方](../../artifacts/p6/browser/minimum-light-zh-integrations.png) · [滚动到底](../../artifacts/p6/browser/minimum-light-zh-integrations-bottom.png) |
| 第三方 | Herdr 安装、配置、渠道及确认 UI | [对比](../../artifacts/p6/browser/desktop-dark-en-third-party.png) | [对比](../../artifacts/p6/browser/minimum-light-zh-third-party.png) |
| 摘要 | Provider、API 参数、Webhook 附原文和测试 | [对比](../../artifacts/p6/browser/desktop-dark-en-summary.png) | [对比](../../artifacts/p6/browser/minimum-light-zh-summary.png) |
| 系统 | 自启、静默启动、关闭行为、Dock、回焦 | [对比](../../artifacts/p6/browser/desktop-dark-en-system.png) | [对比](../../artifacts/p6/browser/minimum-light-zh-system.png) |
| 关于 | 版本、更新状态、原项目链接与作者资料 | [对比](../../artifacts/p6/browser/desktop-dark-en-about-project.png) | [对比](../../artifacts/p6/browser/minimum-light-zh-about-project.png) |

侧栏覆盖所有页面。另执行键盘焦点、主题切换、配置变更及外部 revision 刷新、Watch 断连和恢复事件、通知测试按钮及结果显示。 [原始指标](../../artifacts/p6/browser/results.json)

| 状态 | 像素差异 | 结果 |
| --- | ---: | --- |
| 启动加载 | 0.000% | [对比](../../artifacts/p6/browser/loading.png) |
| 启动错误 | 0.436% | 将旧 sidecar 提示替换为桌面运行时配置失败提示，点击重试恢复页面。 [对比](../../artifacts/p6/browser/initialization-error.png) |
| 关闭弹窗 | 0.000% | 托盘、退出、取消及记住选择的布局一致。 [对比](../../artifacts/p6/browser/close-dialog.png) |

```text
npm run test:desktop-ui
```

原始截图对比、状态图和 JSON 由脚本输出到 `artifacts/p6/browser`。默认上游路径是当前工程的同级 `ai-cli-complete-notify`。可在命令后的 `--` 后传上游绝对路径和输出目录。
