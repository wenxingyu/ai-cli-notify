# AI CLI Notify

[简体中文](README_zh.md)

AI CLI Notify delivers completion, failure, and supported input-required notifications for AI coding tools. The Rust executable includes a standalone CLI and an optional single-user daemon. The desktop app uses Tauri and React. Packaged builds run without Node.js.

The integration supports Claude Code, Codex, Gemini CLI, OpenCode, ZCode, DeepSeek Harness, Grok CLI, Antigravity, and Herdr. Watch mode reads Claude, Codex, and Gemini session files. Desktop, sound, Webhook (Feishu/Lark, DingTalk, WeCom, and generic HTTP), Telegram, SMTP, and Gotify can be configured per source. AI summaries are optional.

## Quick start

Add the CLI package directory to your PATH, or run the executable beside the desktop app.

```sh
ai-reminder paths
ai-reminder env-status --create-example
ai-reminder hooks status
ai-reminder hooks preview --target codex
ai-reminder hooks install --target codex
```

Open Channels in the desktop app to configure and test a destination. For watching existing session files, use `ai-reminder watch --sources codex`. To enable persistent queuing, run `ai-reminder daemon start`. On Windows, the executable is `ai-reminder.exe`.

## Build and verify

```sh
cargo build --locked --release -p notify-cli -p notify-sources --bins
cargo test --locked --workspace
npm ci
npm run typecheck
npm run build:runtime -- --debug
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

On a Windows x64 host, `npm run dist:windows` builds the NSIS installer. Other target commands, installation, upgrades, and Hook reinstallation are covered in the [installation guide](docs/installation/README.md). The [P7 release report](docs/migration/P7-release-report.md) records the verified Windows packages, unresolved compatibility items, and outstanding platform checks.

## Documentation

- [Architecture](docs/architecture/overview.md)
- [Performance and reproduction commands](docs/performance/README.md)
- [Migration and upstream compatibility](docs/migration/P7-compatibility-matrix.md)
- [Troubleshooting](docs/troubleshooting/README.md)

This ISC-licensed migration uses ZekerTop's AI CLI Complete Notify v2.20.0 as its compatibility baseline. [Upstream repository](https://github.com/ZekerTop/ai-cli-complete-notify) · [License](LICENSE)
