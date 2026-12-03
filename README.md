<p align="center">
  <img src="https://raw.githubusercontent.com/F0Rextasy/hudpill/main/assets/logo.svg" alt="hudpill hardware capsule logo" width="280" />
</p>

<h1 align="center">hudpill</h1>

<p align="center">
  <strong>797 KB native Rust HUD for parallel coding agents: Win32 floating pill + expandable Approve/Deny drawer + system tray on Windows, and interactive cross-OS ANSI TUI on macOS, Linux, and Windows.</strong><br/>
  Zero Electron. Zero WebView2. One-click blocking approval for Claude Code, multi-agent hooks for Codex/OpenCode/Cursor/Gemini, and authenticated SSH telemetry.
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

| Spec | Typical Electron HUD | `hudpill` (Rust `v0.3.0`) |
|---|---:|---:|
| Windows Release Binary (`x86_64-pc-windows-msvc`) | 150-250 MB | **797 KB (816,128 bytes)** |
| External Runtime / Browser Engine | Chromium + Node.js | **None (0)** |
| IPC Transport & Auth | Heavy RPC / WebSocket | **Authenticated NDJSON over `127.0.0.1:47821` (32-byte bearer token)** |
| Idle Redraw Overhead (Win32 Pill) | Continuous timers | **0% idle polling (event-driven `PostMessageW`)** |
| Measured `hudpill emit` Latency | 20-80 ms | **<2 ms (100 ms fail-open timeout for hooks)** |
| Interactive Approvals | Switch back to terminal | **One-click `[Approve]` / `[Deny]` drawer, TUI hotkeys (`a`/`d`), or CLI** |
| Platform Renderers | Often single-OS | **Native Win32 Floating Pill + Tray (Windows) + Interactive ANSI TUI (macOS/Linux/Windows)** |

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

- **One-Click Blocking Approval (`PermissionRequest`):** `hudpill emit --from-claude-hook --wait-approval` registers a pending approval on the daemon, waits for you to click `[Approve]` / `[Deny]` in the Win32 drawer, press `a` / `d` in the interactive TUI, or run `hudpill approve <session>` / `hudpill deny <session> --reason ...`, and prints Claude Code's official `PermissionRequest` decision JSON with exit `0`. Fails open cleanly (exit `0`, empty stdout) if the daemon is offline or `--approval-timeout-secs` expires.
- **Win32 Floating Pill + Drawer + System Tray (Windows):** Per-Monitor DPI v2 aware, double-buffered GDI with semicircular pill curvature, drag-to-reposition, click-to-expand multi-session drawer with `[Approve]` / `[Deny]` / `[Jump]` buttons, native system tray icon (`Shell_NotifyIconW`) with right-click quick actions, and optional `--sound` chime (`MessageBeep`).
- **Interactive Cross-OS ANSI TUI (macOS, Linux, Windows `--tui`):** Alternate screen buffer, cursor hide/restore, zero-flicker dirty-flag redraws, non-blocking keyboard controls (`j`/`k` or arrows select, `a` approve, `d` deny, `c` clear done, `Enter` focus jump via Win32 / macOS `osascript` / Linux `wmctrl`, `q` quit), plus `--sound` BEL / desktop notifications (`osascript` on macOS, `notify-send` on Linux).
- **Multi-Agent Hook Adapters (5 Agents):** `hudpill hook install <agent>` supports `claude` (`~/.claude/settings.json`), `codex` (`~/.codex/config.toml`), `opencode` (`~/.config/opencode/plugins/hudpill.js`), `cursor` (`~/.cursor/hooks.json`), and `gemini` (`~/.gemini/settings.json`) with atomic writes, `.bak` preservation, selective uninstall, and idempotency.
- **Hardened Local IPC & Diagnostics:** Generates a 32-byte random bearer token in `~/.hudpill/token` (`0600` on Unix), strips ANSI/OSC/C0/C1 control sequences on ingress, bounds IPC frames to 64 KiB, caps sessions at 64, keeps `hudpill kill` disabled by default (`--allow-kill` opt-in with local user ownership verification), and includes `hudpill doctor [--json]`.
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

# Or POSIX installer (macOS & Linux, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/F0Rextasy/hudpill/main/install.sh | sh

# Homebrew formula & Scoop manifest included under packaging/
# packaging/homebrew/hudpill.rb · packaging/scoop/hudpill.json

# Optional: add the companion agent skill (Claude Code, Codex, Cursor, Antigravity)
npx skills add F0Rextasy/hudpill

# Prebuilt binaries (Windows, macOS arm64/x64, Linux musl/gnu) + SHA256SUMS:
# https://github.com/F0Rextasy/hudpill/releases
```

## Quick Start

```bash
# 1. Start the native Win32 pill + tray (Windows) or interactive ANSI TUI (macOS/Linux; add --tui on Windows)
hudpill --sound

# 2. Wire agent hooks automatically (preserves original .bak backup, idempotent)
hudpill hook install claude
hudpill hook install codex
hudpill hook install cursor
hudpill hook install gemini
hudpill hook install opencode

# 3. Verify token permissions, loopback IPC reachability, installed hooks, and UI mode
hudpill doctor

# 4. Push a status event or resolve a pending approval from CLI
hudpill emit --agent codex --session s1 --state needs-approval --repo hudpill --msg "Run db migration?" --cost-usd 0.03
hudpill approve s1 --reason "migration verified"
hudpill deny s1 --reason "hold off on prod drop"

# 5. Query aggregated sessions, clear finished entries, or stop a stuck process (requires --allow-kill)
hudpill status --json
hudpill clear
hudpill kill s1
```

## Who is this NOT for?

- If you only run one coding agent in a single foreground terminal and never switch windows, you do not need a floating HUD.
- If you need a native macOS Notch (`NSPanel`) or Linux Wayland layer-shell overlay today, note that `hudpill v0.3.0` ships a native floating pill + drawer + tray on Windows and an interactive ANSI terminal TUI (`--tui`) with `osascript` / `notify-send` / `wmctrl` helpers on macOS and Linux.
- If you want voice dictation or meeting transcription, look at macOS suites like Coucou. `hudpill` is intentionally a 797 KB single-purpose coding-agent status HUD.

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
