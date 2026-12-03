# Daemon IPC

设计 v1 本地、单用户 IPC。Unix domain socket 以用户私有目录与权限隔离，Windows Named Pipe 用当前用户 SID ACL；发现信息由数据目录与 profile 标识派生。WSL 的 Linux daemon 与 Windows 原生通知通过明确的平台适配边界连接。单实例锁带进程与握手校验；仅在验证 owner 不存在时回收陈旧监听终点。旧 `app.host/port` 兼容读写，不作为默认对外监听。

采用 4 byte big-endian 长度 + UTF-8 JSON 帧，设计上限 1 MiB；过大输入单独报错。首帧 `hello` 交换 `major/minor` 与 capabilities。每请求带 `requestId, method, params`，响应形态 `{requestId,ok,result}` 或 `{requestId,ok:false,error:{code,message,retryable,details?}}`。事件为 `{event,seq,data}`，序号仅在 daemon generation 内单调递增；重连时用 generation+seq，缺口回读状态和日志。未知可选字段保留前向兼容，破坏性升级使用 major。消息体不得接受无边界路径、命令或凭据透传。结构化错误覆盖 INVALID_REQUEST、VERSION_MISMATCH、UNAVAILABLE、CONFLICT、BACKPRESSURE、PERMISSION_DENIED、INTERNAL。

| 操作 | 行为 |
| --- | --- |
| status / config.get / config.patch / paths | 单次请求与快照 revision；旧 CLI 的浅层 patch 保持映射，typed patch 用 revision |
| event.ingest / notify.test | 按事件 ID 幂等登记，区分 accepted 和最终投递。同步旧 CLI 可等待有界报告 |
| watch.start / watch.stop / watch.status | 控制 Watch profile；重复请求返回当前状态 |
| logs.subscribe / logs.read | 脱敏、限量、有背压的日志/状态事件 |
| hooks.status / hooks.preview / hooks.install / hooks.uninstall / hooks.mount | 固定 Source/动作、应用自有变更，报告具体步骤 |
| daemon.shutdown | 等待配置写和 outbox 提交，超时后保存未完成状态 |

短工具命令可本地执行；必须发送的 Hook 客户端在 daemon 缺失时尝试有界启动并在失败时按旧 stdout 完成，同时可靠记录故障。接受端重试只用原事件 ID。启动失败、旧服务版本和异常退出分别执行独立恢复测试。
