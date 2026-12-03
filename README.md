<p align="center">
  <img src="https://raw.githubusercontent.com/F0Rextasy/hudpill/main/assets/logo.svg" alt="hudpill hardware capsule logo" width="280" />
</p>

<h1 align="center">hudpill</h1>

<p align="center">
  <strong>704 KB native Rust HUD for parallel coding agents: Win32 floating pill on Windows + cross-OS ANSI TUI on macOS, Linux, and Windows.</strong><br/>
  Zero Electron. Zero WebView2. Authenticated local NDJSON telemetry for Claude Code, Codex, OpenCode, Cursor, and remote SSH sessions.
</p>

<p align="center">
  <a href="https://github.com/F0Rextasy/hudpill/actions/workflows/ci.yml"><img src="https://github.com/F0Rextasy/hudpill/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://crates.io/crates/hudpill"><img src="https://img.shields.io/crates/v/hudpill.svg" alt="crates.io" /></a>
  <a href="https://github.com/F0Rextasy/hudpill/blob/main/LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust" alt="Rust 1.87+" /></a>
  <a href="https://t.me/BigBull_App"><img src="https://img.shields.io/badge/Telegram-Community-26A5E4?logo=telegram&logoColor=white" alt="Telegram Community" /></a>
  <a href="https://kreosus.com/f0rextasy"><img src="https://img.shields.io/badge/Kreosus-Support-E91E63" alt="Support on Kreosus" /></a>
</p>

---

## Live Capture (Win32 Floating Pill + `--tui` Console)

Unedited Windows `PrintWindow` capture of the compiled `hudpill.exe` binary transitioning through `IDLE`, `ACTIVE`, pulsing `APPROVE`, and `DONE`:

<p align="center">
  <img src="https://raw.githubusercontent.com/F0Rextasy/hudpill/main/assets/demo.gif" alt="Real Windows capture of hudpill.exe native Win32 pill and live --tui console" width="100%" />
</p>

<details>
<summary>View still capture of live APPROVE alert state</summary>
<p align="center">
  <img src="https://raw.githubusercontent.com/F0Rextasy/hudpill/main/assets/hero-real.png" alt="Real Windows still capture of hudpill.exe native Win32 pill in APPROVE state" width="100%" />
</p>
</details>

## Hardware Spec Sheet

| Spec | Typical Electron HUD | `hudpill` (Rust `v0.2.0`) |
|---|---:|---:|
| Windows Release Binary (`x86_64-pc-windows-msvc`) | 150-250 MB | **704 KB (721,408 bytes)** |
| External Runtime / Browser Engine | Chromium + Node.js | **None (0)** |
| IPC Transport & Auth | Heavy RPC / WebSocket | **Authenticated NDJSON over `127.0.0.1:47821` (32-byte bearer token)** |
| Idle Redraw Overhead (Win32 Pill) | Continuous timers | **0% idle polling (event-driven `PostMessageW`)** |
| Measured `hudpill emit` Latency | 20-80 ms | **<2 ms (100 ms fail-open timeout for hooks)** |
| Platform Renderers | Often single-OS | **Native Win32 Floating Pill (Windows) + Cross-OS ANSI `--tui` (macOS/Linux/Windows)** |

## Signal Bus & State Priority

<p align="center">
  <img src="https://raw.githubusercontent.com/F0Rextasy/hudpill/main/assets/architecture.svg" alt="hudpill signal bus: agent hooks to loopback NDJSON IPC to priority engine and Win32/TUI renderers" width="100%" />
</p>

When 2 to 4 background coding agents run concurrently, `hudpill` always surfaces the highest-urgency session at the top of your screen:

| Priority | Badge | Visual Cue | Trigger |
|---:|---|---|---|
| 1 | `APPROVE` | Pulsing amber/red border | Blocked `PermissionRequest` / `Bash` / tool approval prompt |
| 2 | `ERROR` | Solid crimson border | `PostToolUseFailure` or non-zero exit |
| 3 | `ACTIVE` | Cyan status LED | Agent actively running tools or editing |
| 4 | `DONE` | Green status LED | Session completed cleanly (auto-evicted after 5 min) |
| 5 | `IDLE` | Muted titanium border | No active sessions |

- **Win32 Floating Pill (Windows):** Per-Monitor DPI v2 aware, double-buffered GDI with semicircular pill curvature, drag-to-reposition, left-click Focus Jump (walks parent process tree to raise the owning terminal/IDE window without un-maximizing), and right-click context menu (Jump / Clear Done / Quit).
- **Cross-OS ANSI TUI (macOS, Linux, and Windows `--tui`):** Alternate screen buffer, cursor hide/restore, dirty-flag redraws, high-contrast status badges, and Unicode-safe truncation.
- **Claude Code Hooks (7 Events + Live Cost):** `hudpill hook install claude` registers `PermissionRequest`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `Notification`, `Stop`, and `SessionEnd` with valid matchers, preserves existing user hooks and the original `.bak` backup, tails `transcript_path` JSONL for live token & USD cost, and fails open silently (`exit 0`, 100 ms timeout) when `hudpill` is not running.
- **Hardened Local IPC & Panic Kill:** Generates a 32-byte random bearer token in `~/.hudpill/token` (`0600` on Unix), strips ANSI/OSC/C0/C1 control sequences on ingress, bounds IPC frames to 64 KiB, caps sessions at 64, and keeps `hudpill kill` disabled by default (`--allow-kill` opt-in with local user ownership verification).
- **Authenticated SSH Tunnel:** Forward the local loopback port and export `HUDPILL_TOKEN` (from your local `~/.hudpill/token`) on the remote host:
  ```bash
  ssh -R 47821:127.0.0.1:47821 user@dev-server
  export HUDPILL_TOKEN="<contents of local ~/.hudpill/token>"
  ```

## Install

```bash
# Install from crates.io (Rust 1.87+)
cargo install hudpill

# Or install prebuilt binary via cargo-binstall
cargo binstall hudpill

# Optional: add the companion agent skill (Claude Code, Codex, Cursor, Antigravity)
npx skills add F0Rextasy/hudpill

# Prebuilt binaries (Windows, macOS arm64/x64, Linux musl/gnu) + SHA256SUMS:
# https://github.com/F0Rextasy/hudpill/releases
```

## Quick Start

```bash
# 1. Start the native Win32 pill (Windows) or ANSI TUI (macOS/Linux; add --tui on Windows)
hudpill

# 2. Wire all 7 Claude Code hooks automatically (preserves original settings.json.bak)
hudpill hook install claude

# 3. Push a status event from any script, CLI, or agent hook (auto-reads ~/.hudpill/token)
hudpill emit --agent codex --session s1 --state needs-approval --repo hudpill --msg "Run db migration?" --cost-usd 0.03

# 4. Query aggregated sessions and daily cost as JSON
hudpill status --json

# 5. Clear finished sessions or stop a stuck process (requires starting hudpill with --allow-kill)
hudpill clear
hudpill kill s1
```

## Who is this NOT for?

- If you only run one coding agent in a single foreground terminal and never switch windows, you do not need a floating HUD.
- If you need a native macOS Notch (`NSPanel`) or Linux Wayland layer-shell overlay today, note that `hudpill v0.2.0` ships a native floating overlay on Windows and an ANSI terminal TUI (`--tui`) on macOS and Linux.
- If you want voice dictation or meeting transcription, look at macOS suites like Coucou. `hudpill` is intentionally a 704 KB single-purpose coding-agent status HUD.

## Related F0Rextasy Open-Source Tools

| Project | Purpose |
|---|---|
| [`bigbullui`](https://github.com/F0Rextasy/bigbullui) | 634 editorial-grade React & Tailwind UI components + zero-backend local MCP server |
| [`mcpdiet`](https://github.com/F0Rextasy/mcpdiet) | Cut MCP schema token bloat by ~85% by compiling tool catalogs into on-demand skills |
| [`slopgate`](https://github.com/F0Rextasy/slopgate) | Zero-LLM tree-sitter diff gate blocking AI coding slop, leaked secrets, and weakened tests |
| [`shellveil`](https://github.com/F0Rextasy/shellveil) | Local secret redaction proxy and env-vault wrapper for coding agents |
| [`readmeclip`](https://github.com/F0Rextasy/readmeclip) | Deterministic terminal/desktop GIF & clip recorder built for README demos |

## Community & Support

- **Telegram Community:** https://t.me/BigBull_App
- **Support on Kreosus:** https://kreosus.com/f0rextasy
- **Security Policy:** [SECURITY.md](https://github.com/F0Rextasy/hudpill/blob/main/SECURITY.md)
- **Issues & Feature Requests:** https://github.com/F0Rextasy/hudpill/issues

## Star History

<a href="https://star-history.com/#F0Rextasy/hudpill&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=F0Rextasy/hudpill&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=F0Rextasy/hudpill&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=F0Rextasy/hudpill&type=Date" />
  </picture>
</a>

## License

MIT © 2026 F0Rextasy.
