# 故障排查

| 症状 | 检查办法 |
| --- | --- |
| Hook 表示执行成功，渠道无消息 | 检查来源和全局开关、耗时阈值、重复抑制与渠道诊断。Codex 和 Gemini 的 `{}` 是原生 Hook 合同。Daemon 回执代表已经入队，送达结果可用 `ai-reminder daemon status --event-id <id>` 查询。 |
| Hook 没有调用 Rust | 执行 `ai-reminder hooks status --target <source>`，对照预览命令与现有客户端配置。移动目录或升级旧版本后重新安装该来源 Hook，重载宿主并检查信任提示。 |
| Watch 不发现文件 | 用 `ai-reminder watch --sources codex` 查看选中日志根、跟随状态和对账。检查客户端与 Daemon 的 `CODEX_HOME` 等实际环境一致。子 Agent、Fork 的继承历史以及未完成的工具周期都会被过滤。 |
| 明明已经保存设置，后台仍使用旧值 | 比较前台和后台的 `paths` / `env-status`，排查显式 ENV 文件、继承环境和当前目录。执行 `ai-reminder daemon reload-config`。 |
| Daemon 无法启动 | 执行 `ai-reminder daemon health` 并检查同一 profile 的状态。确保 `<data-dir>/daemon` 是本用户的私有目录，旧文件状态正常。通过服务管理器启动时检查其环境和身份。 |
| 网络超时后无重试或消息偶尔重复 | HTTP 429/5xx 按策略补发。超时且远端接收结果未知时在 dedupe 窗口内抑制重发，先查渠道收件记录。远端接受与本地写回之间的进程中断可能导致重放。 |
| 系统弹窗或声音无提示 | 检查 OS 通知权限、专注模式、托盘与声音设置。Windows 上未注册 AppUserModelID 可能走 Shell Balloon。Linux 需运行可用的桌面通知服务。 |
| 摘要错误 | 用 `ai-reminder summary-test` 检查 provider 的 URL、模型和凭据来源。摘要关闭或失败时、预算不足时仍可发送原文。 |

提交故障资料时提供版本、操作系统、来源、命令退出码及脱敏后的相关日志。隐藏完整 Webhook URL、Token、SMTP 密码、模型密钥和任务 transcript。配置备份、环境文件和 Daemon DB 均可能含敏感字段。 [数据与 IPC](../architecture/daemon-ipc.md) · [兼容性差异](../migration/P7-compatibility-matrix.md)
