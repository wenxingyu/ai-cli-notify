# AI CLI Notify — Rust 重构提示词包

本压缩包用于交给 Codex / Claude Code 执行 AI CLI Complete Notify 的 Rust 重构。

## 已确定的架构决策

- 新建独立 Rust 仓库，不直接修改原项目。
- 保留 React 18 + TypeScript + Tauri 2 桌面 UI。
- Rust 实现全部核心能力，移除 Node.js 核心运行时和 Sidecar。
- Hybrid 运行模式：Standalone CLI + 可选 Daemon。
- CLI、Daemon、Tauri 共用同一套 Rust Core。
- Watch 默认采用操作系统文件事件驱动，并保留低频对账机制。
- 原项目作为只读功能参考：<https://github.com/ZekerTop/ai-cli-complete-notify>

## 推荐目录

```text
workspace/
├── ai-cli-notify/                  # 新工程，Codex 工作目录
└── ai-cli-complete-notify/         # 原项目，只读参考
```

## 桌面开发

桌面端开发可执行 `npm ci` 和 `npm run dev`。Windows 安装包使用 `npm run dist:windows`，便携目录使用 `npm run dist:portable`。macOS、Linux 的构建命令与桌面接口见 [桌面集成](docs/architecture/desktop-integration.md)。Node 用于构建 React 界面，桌面通知运行时随包提供为 Rust 二进制。

## 执行顺序

1. 将本目录中的 `CLAUDE.md` 放到新工程根目录；Codex 也应遵守其中约束。
2. 先执行 `prompts/P0-audit.md`。
3. 人工 Review P0 产物，确认功能矩阵、兼容性矩阵、架构和测试基线。
4. 依次执行 P1 至 P7。每阶段完成后必须停下等待人工 Review，不得自动进入下一阶段。
5. 每个阶段独立提交，保持可回滚。

## 重要执行规则

- P0 是审计与基线阶段，不应提前大规模编码。
- 不得臆测原项目行为；必须阅读实际源码、测试、配置和 UI。
- 未审计到的功能要标记“待确认”，不能标记为已迁移。
- 不允许为追求性能删减功能或降低通知准确性。
- 性能指标均为目标值，必须通过真实基准测试验证。
- 任何阶段都不得擅自发布 GitHub Release。
