<div align="center">
  <img src="assets/logo.svg" alt="hudpill logo" width="96" height="96" />
  <h1>hudpill</h1>
  <p><strong>A 643 KB native Rust Dynamic Island HUD for your coding agents.</strong></p>
  <p>macOS has Coucou and CodeNotch. Windows and Linux devs get <code>hudpill</code>: live approval alerts, multi-agent token &amp; cost tracking, one-click Focus Jump, and Panic Kill in a single 0.63 MB Rust binary (zero Electron, zero WebView2).</p>
  <p>
    <a href="https://github.com/F0Rextasy/hudpill/actions/workflows/ci.yml"><img src="https://github.com/F0Rextasy/hudpill/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
    <a href="https://crates.io/crates/hudpill"><img src="https://img.shields.io/crates/v/hudpill.svg" alt="crates.io" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
    <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust" alt="Rust 1.87+" /></a>
    <a href="https://t.me/BigBull_App"><img src="https://img.shields.io/badge/Telegram-Community-26A5E4?logo=telegram&logoColor=white" alt="Telegram Community" /></a>
    <a href="https://kreosus.com/f0rextasy"><img src="https://img.shields.io/badge/Kreosus-Support-E91E63" alt="Support on Kreosus" /></a>
  </p>
</div>

<p align="center">
  <img src="assets/demo.gif" alt="hudpill Dynamic Island 4-state animation: idle, thinking, needs approval, done" width="100%" />
</p>

## Why hudpill

When you run 2-4 background coding agents (Claude Code, Codex, OpenCode, Cursor, Antigravity), one silently stalls on a `Bash` permission prompt for 15 minutes while another finishes or burns tokens in a loop.

<p align="center">
  <img src="assets/architecture.png" alt="hudpill architecture: coding agent hooks to local NDJSON IPC to native Dynamic Island pill" width="100%" />
</p>

- **643 KB Pure Rust Binary:** No Electron, no WebView2, no Node runtime, no Tokio bloat. Uses native Win32 topmost layered GDI pill on Windows and a crisp ANSI terminal HUD (`--tui`) on macOS, Linux, and Windows.
- **Priority State Engine:** `APPROVE` overrides `ERROR`, which overrides `ACTIVE`, `DONE`, and `IDLE`, so a blocked permission prompt always surfaces immediately with a pulsing amber/red border.
- **One-Command Claude Code Hooks:** `hudpill hook install claude` idempotently merges `PreToolUse`, `PostToolUse`, `Notification`, and `Stop` hooks into `~/.claude/settings.json` after writing a `.bak` backup.
- **Remote SSH Ready:** Because `hudpill` speaks plain NDJSON over loopback TCP (`127.0.0.1:47821`), forwarding `ssh -R 47821:127.0.0.1:47821` lets remote server agents drive your local desktop pill with sub-millisecond latency.
- **One-Click Focus Jump & Panic Kill:** Left-click the Windows pill to bring the agent's terminal to the foreground, right-click to quit cleanly, or run `hudpill kill <session>` to stop a runaway process.

## Measured Footprint

| Metric | Typical Electron HUD | `hudpill` (Rust v0.1.0) |
|---|---:|---:|
| Release Binary Size (`x86_64-pc-windows-msvc`) | 150-250 MB | **643 KB (0.63 MB)** |
| Runtime Dependencies | Chromium + Node.js | **0** |
| IPC Latency (`hudpill emit`) | 20-80 ms | **<2 ms** |
| Supported OS | Often macOS-only | **Windows, macOS, Linux** |

## Install

```bash
# 1. Install from crates.io (Rust 1.87+)
cargo install hudpill

# 2. Optional: install the companion agent skill (Claude Code, Codex, Cursor, Antigravity)
npx skills add F0Rextasy/hudpill

# Or download a prebuilt binary for Windows, macOS, or Linux:
# https://github.com/F0Rextasy/hudpill/releases
```

## Quick Start

```bash
# 1. Launch the native Dynamic Island pill (Windows) or live TUI HUD (macOS/Linux)
hudpill

# 2. Wire Claude Code hooks automatically (creates settings.json.bak first)
hudpill hook install claude

# 3. Emit an update from any agent, CLI, or CI script
hudpill emit --agent codex --session s1 --state needs-approval --repo my-app --msg "Run migration?"

# 4. Inspect active sessions and cumulative cost as JSON
hudpill status --json

# 5. Clear completed sessions or Panic Kill a runaway session
hudpill clear
hudpill kill s1
```

## Who is this NOT for?

- If you only run one coding agent in a single foreground terminal and never switch windows, you do not need a floating HUD.
- If you want a full voice dictation or meeting-notes assistant, look at macOS-centric suites like Coucou. `hudpill` is intentionally a 643 KB single-purpose coding-agent status pill.

## Community & Support

- **Telegram Community:** https://t.me/BigBull_App
- **Support on Kreosus:** https://kreosus.com/f0rextasy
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
