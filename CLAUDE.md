# CLAUDE.md — AI CLI Notify Development Rules

## Project Identity

AI CLI Notify is a high-performance, cross-platform AI coding agent notification runtime.

- Primary language: Rust
- Desktop: Tauri 2 + React 18 + TypeScript
- Original reference: https://github.com/ZekerTop/ai-cli-complete-notify
- The original repository is a read-only functional reference.

## Confirmed Architecture Decisions

1. Create a new, independent repository.
2. Keep the existing React + Tauri desktop UX.
3. Replace Node.js core logic with Rust.
4. Support Hybrid runtime: standalone CLI plus optional daemon.
5. CLI, daemon and desktop must share the same Rust Core implementation.
6. Watch is event-driven by default, with low-frequency reconciliation as a safety net.
7. AI Summary is optional and must never block the basic notification path.

## Architecture Rules

- Core business logic must be implemented in Rust.
- React is presentation and interaction only.
- Tauri is the desktop integration layer.
- Source adapters and notification channels must be independently testable.
- Core must not depend on CLI, Tauri, or concrete channel implementations.
- IPC must use a versioned protocol.
- Standalone mode must work without a daemon.
- Daemon mode must not implement a second, divergent completion detector.

## Engineering Rules

- Use stable Rust and Cargo Workspace.
- Prefer explicit types over dynamic JSON where practical.
- Avoid unnecessary dependencies and unnecessary async code.
- Use bounded channels and bounded concurrency.
- Never block Tokio worker threads with long-running synchronous operations.
- Never hold locks across `.await`.
- Use structured logging.
- Never log credentials, tokens, or sensitive webhook URLs.
- Persistent writes must be crash-safe.
- Cross-process state updates and notification claims must be concurrency-safe.
- Use platform-native APIs where justified, but keep portable abstractions and fallbacks.
- Do not claim a performance improvement without benchmark evidence.

## Compatibility Rules

Never silently remove existing functionality.

Preserve or explicitly document changes to:
- CLI commands and semantics
- JSON configuration and defaults
- Environment variables
- Hook formats and installation behavior
- Source-specific lifecycle behavior
- Notification payloads and templates
- State and deduplication behavior
- Desktop pages, UX and lifecycle behavior

Unknown configuration fields must not be silently discarded.

## Testing Rules

Every completed feature must include appropriate tests:
- Unit tests
- Integration tests
- Golden fixtures
- Compatibility tests
- Concurrency tests
- Cross-platform tests
- Benchmarks where performance is relevant

Never claim tests passed without executing them. Record exact commands and results.

## Git Rules

- Keep commits small and logically complete.
- Each phase must produce reviewable changes.
- Never modify the original repository.
- Do not mix unrelated changes.
- Commit Cargo.lock for applications.
- Do not force-push shared branches.
- Do not automatically publish releases.

## Phase Workflow

For each phase:

1. Read relevant architecture and migration documents.
2. Inspect current source and tests.
3. Write an implementation plan.
4. Implement incrementally.
5. Run formatting, lint and relevant tests.
6. Run regression tests.
7. Review compatibility and security.
8. Update documentation.
9. Generate an acceptance report with evidence.
10. Stop for human review.

Do not automatically start the next phase.

## Definition of Done

A feature is complete only when implementation, tests, compatibility review, error handling, documentation and acceptance evidence are complete.
