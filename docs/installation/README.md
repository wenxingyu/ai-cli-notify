# 安装、升级与配置迁移

## 选择产物

| 产物 | 入口 |
| --- | --- |
| Windows NSIS | 当前用户安装。运行开始菜单中的 `ai-cli-notify`。安装版和便携版都使用 WebView2。 |
| Windows 便携 ZIP | 解压到固定目录，运行 `ai-cli-notify.exe`。保留同目录的 `ai-reminder.exe`。 |
| Windows CLI/Daemon ZIP | 解压并将目录加入 PATH。主命令是 `ai-reminder.exe`，`notify-hook.exe` 用于旧集成和独立收件箱。Daemon 通过 `ai-reminder.exe daemon` 提供。 |

Windows x64 的 P7 候选包为本地未签名构建。核对同批次的 SHA-256 后试用。CLI 和便携 ZIP 含第三方许可文本归档。评审 NSIS 时使用同批次的 `third-party-notices.zip` 和桌面 SBOM。

```powershell
Get-FileHash -Algorithm SHA256 .\ai-cli-notify-2.21.0-windows-x64-setup.exe
Get-Content .\SHA256SUMS
```

## 用户配置与迁移

1. 用旧入口执行 `paths` 和 `env-status`，记录 settings、状态及生效的 ENV 路径。备份数据目录和实际使用的 Source Hook/插件配置。先停止旧 Watch 和后台服务，避免两套引擎同时投递。
2. 安装或解压到固定路径，用新入口执行 `paths`。默认使用 `APPDATA/ai-cli-complete-notify` 或 `~/.ai-cli-complete-notify`。数据目录可由 `AI_CLI_COMPLETE_NOTIFY_DATA_DIR` 显式定位。旧路径变量和特定打包场景的顺序见[兼容性契约](../migration/compatibility.md)。
3. 在同一用户数据根下复用 `settings.json`，或将其复制至新根。旧配置读取时会归一化，通过保存写入 v2 配置。遇到迁移内容时保留原文件字节备份及未知字段。用 `env-status` 核对首个生效的 ENV 文件。旧版二进制旁的 `.env` 需复制到明确指定的新路径，或用 `AI_CLI_COMPLETE_NOTIFY_ENV_PATH` 指向原文件。
4. 对使用的每个来源先执行 `ai-reminder hooks preview --target <source>`，再执行 `ai-reminder hooks install --target <source>` 和 `ai-reminder hooks status --target <source>`。Hook 使用绝对可执行路径。原程序位于旧目录或移动便携目录后，应重新登记。Codex 等需要客户端信任确认的来源按宿主提示操作。Windows NSIS 安装完成后会自动执行 `ai-reminder hooks update`，仅刷新已安装 Hook 的可执行路径，不新增来源；卸载前会自动执行 `ai-reminder hooks uninstall` 清理本应用安装的 Hook。使用自定义 `--data-dir` 或 `--daemon-endpoint` 时，安装后请再用对应参数执行一次 `hooks install` 以保留原参数。
5. 如需持久队列，执行 `ai-reminder daemon start` 和 `ai-reminder daemon health`。设置更新后用 `ai-reminder daemon reload-config` 刷新。用应用的「测试」按钮或实际客户端完整回合验证送达。

旧名称的 NSIS 安装版在 Windows 中有独立的安装记录。切换前退出旧版并关闭旧版的开机自启动，切换后可在新版中重新开启。

Windows NSIS 安装包会在升级前自动关闭安装目录中的 `ai-cli-notify.exe` 和 `ai-reminder.exe`，包括托盘和后台 Daemon；升级完成会刷新已安装 Hook 的路径，卸载前会删除本应用安装的 Hook 条目（保留其他工具和用户自己的 Hook）。手动替换便携版或 CLI 文件前，先关闭桌面并停止 Daemon。检查 DB 队列状态并保留整个数据目录的停机快照，便于回退。CLI 与桌面打包版本应一起更新。回退时先停新进程，使用保存的旧可执行文件、配置和 Hook 快照。若已经存在新版本入队且未发送的事件，恢复更早的整个快照会丢掉这些事件，切换前先处理队列。

## 构建目标

```sh
cargo build --locked --release -p notify-cli -p notify-sources --bins
npm ci
npm run dist:windows
python tools/package-release.py artifacts/p7/release
```

Windows 的 NSIS 同次 Build 生成便携所需的两份二进制，打包器从该输出组装 ZIP。独立生成便携目录也可执行 `npm run dist:portable`。自定义模板 `src-tauri/windows/installer.nsi` 基于 tauri-bundler 2.8.1（tauri-cli 2.10.1）；升级 Tauri CLI 或 NSIS 工具链时需同步核对模板占位符，并回归托盘与 Daemon 运行中的升级/卸载流程。

在对应的 macOS 宿主上可执行 `npm run dist:mac -- --target x86_64-apple-darwin` 或 `--target aarch64-apple-darwin`。分发到其他用户前需完成代码签名与公证。在对应 Linux 宿主执行 `npm run dist:linux`，安装 WebKitGTK 4.1 和对应 runner 的托盘及本机打包依赖。Windows ARM64 仍需核对 Tauri、WebView2 与 NSIS 工具链，Linux ARM64 仍需验证 AppImage/deb。 [桌面构建工作流](../../.github/workflows/p6-desktop.yml) · [平台验证结果](../migration/P7-release-report.md)

## GitHub Actions 制品

推送 `main`、与构建有关的 PR 或手动运行 **Desktop and CLI builds**，可从对应运行的 **Artifacts** 下载以下三组制品。每组均包含 CLI/Daemon、桌面包、SHA-256 清单、两份 SBOM 和第三方许可。

| 目标 | 桌面包 | CLI/Daemon |
| --- | --- | --- |
| Windows x64 | NSIS 安装包、Portable ZIP | ZIP |
| macOS Apple Silicon | DMG | tar.gz |
| Linux x64 | AppImage、deb | tar.gz |

从 Actions 下载的 AppImage 如无执行权限，可使用 `chmod +x <package>.AppImage`。CLI 的 tar.gz 保留包内执行权限。 [GitHub Actions 制品权限](https://github.com/actions/upload-artifact#permission-loss)

准备发版时，先推送更新版本号的提交到 `main`。该提交的三平台构建通过后，为同一个提交推送与应用版本一致的 `v<version>` 标签。发布工作流会复用这次构建的制品，重新核对 SHA-256 并上传到同名 GitHub Release 草稿。三平台制品已就绪时，目标是打标签后 3 分钟内生成草稿。

如果对应的 `main` 构建仍在运行，标签工作流会等待它完成。找不到同一提交的完整、有效制品时，标签会执行完整构建。发版前在草稿中核对签名和 P7 待审事项，由维护者确认后发布。 [GitHub Actions](https://github.com/wenxingyu/ai-cli-notify/actions/workflows/p6-desktop.yml)
