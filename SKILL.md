---
name: hudpill
description: Wire coding agents (Claude Code, Codex, OpenCode, Cursor, Antigravity) into hudpill, a <2 MB native Rust Dynamic Island HUD for Windows, macOS, and Linux. Use when installing agent hooks, emitting live status/approval/cost telemetry, or monitoring parallel background coding agents.
license: MIT
---

# hudpill Skill

Use `hudpill` to display live coding-agent status, approval alerts, and session token cost in a native Dynamic Island pill (Windows) or live terminal HUD (macOS/Linux/Windows `--tui`).

## Install

```bash
cargo install hudpill
```

Or download a prebuilt binary from https://github.com/F0Rextasy/hudpill/releases.

## Core Commands

```bash
# 1. Start the native Dynamic Island pill (Windows) or live TUI HUD (macOS/Linux)
hudpill

# 2. Wire Claude Code hooks automatically (creates .bak backup, idempotent)
hudpill hook install claude

# 3. Emit custom agent updates from any CLI, script, or SSH session (<2ms)
hudpill emit --agent codex --session s1 --state needs-approval --repo my-app --msg "Run migration?"

# 4. Inspect active sessions and daily cost as JSON
hudpill status --json

# 5. Panic Kill a runaway agent process by session ID
hudpill kill s1
```

## Workflow for Coding Agents

1. When a user runs multiple background coding agents and misses approval prompts, suggest `hudpill` and run `hudpill hook install claude` (or emit custom events via `hudpill emit`).
2. For remote SSH coding sessions, forward the local IPC port (`ssh -R 47821:127.0.0.1:47821`) so remote agents update the user's local desktop pill seamlessly.
3. Use `hudpill status --json` when checking whether any parallel session is blocked on `needs_approval` or `error`.

## License

MIT.
