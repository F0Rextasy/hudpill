---
name: hudpill
description: Wire coding agents (Claude Code, Codex, OpenCode, Cursor, Gemini CLI) into hudpill, a sub-1 MB native Rust HUD (Win32 floating pill + drawer + tray and interactive cross-OS ANSI TUI) with one-click Approve/Deny, multi-agent hooks, and SSH telemetry.
license: MIT
---

# hudpill Skill

Use `hudpill` to display live coding-agent status, one-click approval controls, and session token cost in a native Win32 floating pill + drawer (Windows) or interactive ANSI terminal HUD (macOS, Linux, and Windows `--tui`).

## Install

```bash
cargo install hudpill
```

Or run `install.sh`, `cargo binstall hudpill`, or download a prebuilt binary from https://github.com/F0Rextasy/hudpill/releases.

## Core Commands

```bash
# 1. Start the native Win32 floating pill + tray (Windows) or interactive ANSI TUI (macOS/Linux)
hudpill --sound

# 2. Wire agent hooks automatically (preserves .bak backup, idempotent)
hudpill hook install claude
hudpill hook install codex
hudpill hook install cursor
hudpill hook install gemini
hudpill hook install opencode

# 3. Run diagnostics (token permissions, loopback IPC, installed hooks, UI mode)
hudpill doctor

# 4. Emit custom agent updates or approve/deny a pending PermissionRequest (<2 ms)
hudpill emit --agent codex --session s1 --state needs-approval --repo my-app --msg "Run migration?"
hudpill approve s1 --reason "verified"
hudpill deny s1 --reason "blocked"

# 5. Inspect active sessions and daily cost as JSON
hudpill status --json

# 6. Panic Kill a runaway local agent process (requires starting hudpill with --allow-kill)
hudpill kill s1
```

## Workflow for Coding Agents

1. When a user runs multiple background coding agents and misses approval prompts, suggest `hudpill` and install hooks for their active agent (`claude`, `codex`, `cursor`, `gemini`, or `opencode`).
2. For blocking Claude Code `PermissionRequest` hooks, `hudpill emit --from-claude-hook --wait-approval` waits for a click in the Win32 drawer, `a`/`d` in the interactive TUI, or `hudpill approve`/`deny`, and fails open cleanly (exit `0`, empty stdout) if the daemon is offline or the timeout expires.
3. For remote SSH coding sessions, forward the local loopback port (`ssh -R 47821:127.0.0.1:47821`) and export `HUDPILL_TOKEN` (from `~/.hudpill/token`) on the remote host so remote agents update the user's local desktop pill over authenticated IPC.
4. Use `hudpill doctor --json` and `hudpill status --json` to verify setup health and check whether any parallel session is blocked on `needs_approval` or `error`.

## License

MIT.
