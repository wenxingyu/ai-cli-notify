# Notification

默认沿用来源开关与阈值、global AND per-Source 渠道路由、通知类别、摘要内容选择及旧版标题和响应。对于旧 `force` 和测试直发保留边界。用户偏好的安全存储、重试预算和持久化策略属于后续设计评审。

| 阶段 | 合同 |
| --- | --- |
| Policy | 禁用/不达阈值/模式过滤/重复返回旧 skipped 原因；使用稳定 routing snapshot |
| Render | 结构化标题、正文、类别、来源、项目、持续时间和时间戳。每渠道独立模板和输出界限 |
| Enrich | 可选摘要有独立 deadline、并发限额和取消。桌面、声音可立即开始。依赖摘要的旧渠道在预算内等待，失败/禁用用原文并保留诊断 |
| Dispatch | 各渠道并行；Webhook 对 URL 去重，兼容模式保留同渠道 URL 顺序。网络、SMTP、系统通知可使用独立队列。跨 URL 并行属于后续评审项 |
| Finalize | 保留旧任意一渠道成功即完成语义与失败重入，但保存 per-destination 结果供诊断和重试。未知发送结果单独标识 |
| Report | CLI 用旧文本和出口规则，UI/IPC 获取 typed outcome、attempt ID 和脱敏错误 |

Webhook 原有 429/5xx 两次补发与 Telegram 格式拒绝后的纯文本回退分别移植。SMTP、Gotify、本地声音等保留其单次语义及本地 fallback；更通用的自动重试按策略版本启用。对限流、失败与取消制定总预算，避免慢渠道阻塞 dedupe lease。仅重试明确可重试且前次未成功的目标；对远端不支持 idempotency 的重复风险记录结果不明。禁止在日志、IPC 订阅和诊断中输出凭据或含 token 的完整 URL。桌面回调使用结构化窗体定位信息，其失败不重发通知。
