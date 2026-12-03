<p align="center">
  <img src="assets/logo.svg" alt="hudpill hardware capsule logo" width="280" />
</p>

<p align="center">
  <strong>643 KB native Rust Dynamic Island HUD for coding agents on Windows, macOS, and Linux.</strong><br/>
  Zero Electron. Zero WebView2. Sub-2 ms local TCP telemetry for Claude Code, Codex, OpenCode, Cursor, and remote SSH sessions.
</p>

<p align="center">
  <a href="https://github.com/F0Rextasy/hudpill/actions/workflows/ci.yml"><img src="https://github.com/F0Rextasy/hudpill/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://crates.io/crates/hudpill"><img src="https://img.shields.io/crates/v/hudpill.svg" alt="crates.io" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow.svg" alt="License: MIT" /></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust" alt="Rust 1.87+" /></a>
  <a href="https://t.me/BigBull_App"><img src="https://img.shields.io/badge/Telegram-Community-26A5E4?logo=telegram&logoColor=white" alt="Telegram Community" /></a>
  <a href="https://kreosus.com/f0rextasy"><img src="https://img.shields.io/badge/Kreosus-Support-E91E63" alt="Support on Kreosus" /></a>
</p>

---

## Live Capture (Real Win32 GDI Pill + `--tui` Console)

Unedited Windows `PrintWindow` capture of the compiled `hudpill.exe` binary transitioning through `IDLE`, `ACTIVE`, pulsing `APPROVE`, and `DONE`:

<p align="center">
  <img src="assets/demo.gif" alt="Real Windows capture of hudpill.exe native Win32 pill and live --tui console" width="100%" />
</p>

<details>
<summary>View still capture of live APPROVE alert state</summary>
<p align="center">
  <img src="assets/hero-real.png" alt="Real Windows still capture of hudpill.exe native Win32 pill in APPROVE state" width="100%" />
</p>
</details>

## Hardware Spec Sheet

| Spec | Typical Electron HUD | `hudpill` (Rust `v0.1.0`) |
|---|---:|---:|
| Windows Release Binary (`x86_64-pc-windows-msvc`) | 150-250 MB | **643 KB (658,432 bytes)** |
| External Runtime / Browser Engine | Chromium + Node.js | **None (0)** |
| IPC Transport | Heavy RPC / WebSocket | **Plain NDJSON over `127.0.0.1:47821`** |
| Measured `hudpill emit` Latency | 20-80 ms | **<2 ms** |
| Native Overlay & Terminal Support | Often macOS-only | **Win32 GDI Pill + Cross-OS ANSI `--tui`** |

## Signal Bus & State Priority

<p align="center">
  <img src="assets/architecture.svg" alt="hudpill signal bus: agent hooks to loopback NDJSON IPC to priority engine and Win32/TUI renderers" width="100%" />
</p>

When 2 to 4 background coding agents run concurrently, `hudpill` always surfaces the highest-urgency session at the top of your screen:

| Priority | Badge | Visual Cue | Trigger |
|---:|---|---|---|
| 1 | `APPROVE` | Pulsing amber/red border | Blocked `Bash` / tool permission prompt |
| 2 | `ERROR` | Solid crimson border | Crashed tool call or non-zero exit |
| 3 | `ACTIVE` | Cyan status LED | Agent actively editing or running tests |
| 4 | `DONE` | Green status LED | Session completed cleanly |
| 5 | `IDLE` | Muted titanium border | No active sessions |

- **One-Click Focus Jump (Windows):** Left-click the floating pill to call `SetForegroundWindow` on the active agent's terminal. Right-click to exit cleanly.
- **Panic Kill:** Run `hudpill kill <session>` to terminate a runaway agent PID immediately.
- **Zero-Config SSH Tunnel:** Forward a single loopback port so agents on a remote Linux box drive your local desktop pill:
  ```bash
  ssh -R 47821:127.0.0.1:47821 user@dev-server
  ```

## Install

```bash
# Install from crates.io (Rust 1.87+)
cargo install hudpill

# Optional: add the companion agent skill (Claude Code, Codex, Cursor, Antigravity)
npx skills add F0Rextasy/hudpill

# Prebuilt binaries for Windows, macOS, and Linux:
# https://github.com/F0Rextasy/hudpill/releases
```

## Quick Start

```bash
# 1. Start the native Win32 pill (Windows) or ANSI HUD (macOS/Linux; add --tui on Windows)
hudpill

# 2. Wire Claude Code hooks automatically (writes settings.json.bak before editing)
hudpill hook install claude

# 3. Push a status event from any script, CLI, or agent hook
hudpill emit --agent codex --session s1 --state needs-approval --repo hudpill --msg "Run db migration?" --cost-usd 0.03

# 4. Query aggregated sessions and daily cost as JSON
hudpill status --json

# 5. Clear finished sessions or stop a stuck process
hudpill clear
hudpill kill s1
```

## Who is this NOT for?

- If you only run one coding agent in a single foreground terminal and never switch windows, you do not need a floating HUD.
- If you want voice dictation or meeting transcription, look at macOS suites like Coucou. `hudpill` is intentionally a 643 KB single-purpose coding-agent status pill.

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
