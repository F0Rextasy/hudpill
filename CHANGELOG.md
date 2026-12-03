# Changelog

All notable changes to `hudpill` are documented in this file.

## [0.3.0] - 2026-12-03

### Added
- **One-Click Blocking Approval Flow (`PermissionRequest`):**
  - Added `RequestApproval` and `ResolveApproval` authenticated IPC commands backed by non-starving bounded waiter threads.
  - Added `hudpill approve <session> [--reason ...]` and `hudpill deny <session> [--reason ...]` CLI subcommands.
  - Extended `hudpill emit --from-claude-hook --wait-approval [--approval-timeout-secs 120]` to wait for user decisions from the Win32 pill drawer, interactive TUI hotkeys, or CLI, emitting Claude Code's official `PermissionRequest` decision JSON (`hookSpecificOutput.decision.behavior = "allow" | "deny"`) with exit `0`, while failing open cleanly (exit `0`, empty stdout) if the daemon is offline or the timeout expires.
- **Win32 Expandable Multi-Session Drawer, System Tray & Sound:**
  - Click the floating Win32 pill to expand a multi-session OLED drawer showing up to 5 active sessions with clickable `[Approve]`, `[Deny]`, and `[Jump]` controls.
  - Added a native Win32 system tray icon (`Shell_NotifyIconW`, cleaned up on `WM_DESTROY`) with right-click quick actions (Approve/Deny Pending, Expand/Collapse Drawer, Jump, Clear Done, Quit).
  - Added `--sound` opt-in alert chime (`MessageBeep` on Windows, terminal BEL on Unix) triggered when a session newly enters `NeedsApproval` or `Error`.
- **Interactive Cross-OS ANSI TUI & OS Helpers:**
  - Added non-blocking keyboard controls to `--tui` (`j`/`k` or Up/Down arrows select, `a` approve, `d` deny, `c` clear done, `Enter` jump focus, `q` quit) while preserving alternate screen, cursor restore, and zero-flicker dirty-flag redraws.
  - Added zero-C-dependency focus and notification helpers for macOS (`osascript`) and Linux (`wmctrl` / `notify-send`).
- **Multi-Agent Hook Adapters & `hudpill doctor`:**
  - Extended `hudpill hook install/uninstall` to support `claude`, `codex` (`~/.codex/config.toml`), `opencode` (`~/.config/opencode/plugins/hudpill.js`), `cursor` (`~/.cursor/hooks.json`), and `gemini` (`~/.gemini/settings.json`) with atomic writes, `.bak` preservation, and idempotency.
  - Added `hudpill doctor [--json]` to verify token permissions, loopback IPC reachability, installed agent hooks across all 5 agents, and platform UI mode.
- **Packaging & Social Preview:**
  - Added `install.sh` (SHA-256 verified POSIX installer), `packaging/homebrew/hudpill.rb`, `packaging/scoop/hudpill.json`, and `1280x640` `assets/og-social.png`.

## [0.2.0] - 2026-12-03

### Security
- Require a 32-byte cryptographically random bearer token (`~/.hudpill/token`, `0600` on Unix, or `HUDPILL_TOKEN` / `--token`) on every IPC RPC request with constant-time validation.
- Disable `hudpill kill` RPC by default (`--allow-kill` opt-in), reject protected PIDs (`<= 1`, self), and verify local user ownership (Windows token SID / Unix UID) before terminating processes.
- Refuse non-loopback `--addr` bindings unless `--allow-non-loopback` and a bearer token are explicitly set.
- Strip all ANSI/VT/OSC/C0/C1 escape sequences on ingress, cap string fields at 512 bytes, cap IPC frames at 64 KiB, cap active sessions at 64, and replace unbounded thread spawning with a fixed worker pool.

### Fixed
- **Claude Code Hooks:** Register all 7 events (`PermissionRequest`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `Notification` with valid `""` catch-all matcher; `Stop`, `SessionEnd` without matcher). Preserve sibling user hooks on uninstall, preserve the original `.bak` backup across repeated installs, use atomic temp+rename writes, and fail cleanly if home directory cannot be resolved.
- **Fail-Open Hook Telemetry:** `hudpill emit --from-claude-hook` uses a 100 ms connect timeout and exits `0` silently when the daemon is offline. Parses `notification_type`, `tool_input` (`command`, `file_path`, `pattern`), and tails `transcript_path` JSONL for live token and USD cost tracking without double-counting.
- **Focus Jump (Windows):** Walk the parent process tree (`CreateToolhelp32Snapshot`) to locate the ancestor terminal/IDE HWND, only call `SW_RESTORE` when minimized (`IsIconic`), attach foreground thread cleanly, and never hold the state mutex across OS calls.
- **State Machine:** Add monotonic `seq: u64` tie-breaker so `snapshot()` and `primary_session()` always agree, exclude `Done` from `active_count`, clear stale `msg`/`tool` on state transition, only clear killed sessions on `Ok(())`, reset daily totals on UTC day rollover, auto-evict `Done` sessions after 5 minutes, and recover cleanly from poisoned mutexes.
- **Win32 Floating Pill:** Per-Monitor DPI v2 awareness, `DT_NOPREFIX | DT_END_ELLIPSIS`, true semicircular pill curvature, double-buffered GDI, leak-free `SetWindowRgn`, event-driven `PostMessageW` redraws (zero idle polling), drag-to-reposition, right-click popup context menu (Jump / Clear Done / Quit), and multi-monitor `rcWork` positioning.
- **ANSI TUI:** Eliminate duplicate `APPROVE` badge, fix hint to `--state needs-approval`, align `COST` column, improve ANSI contrast, add alternate screen + cursor hide/restore + dirty-flag redraw, and Unicode-safe truncation.
- Remove `dirs` crate dependency (using `std::env::home_dir()` on Rust 1.87+) and eliminate the wasted thread in `hudpill daemon`.

### Packaging & CI
- Add `[package.metadata.binstall]` to `Cargo.toml`.
- Upgrade release workflow with a `test` gate, `x86_64-unknown-linux-musl`, `x86_64-apple-darwin`, bundled `LICENSE`/`README.md`, single race-free `publish` job, `SHA256SUMS.txt`, and `actions/attest-build-provenance`.
- Add `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, and issue template.

## [0.1.1] - 2026-05-01

- Fix non-Windows Clippy warnings, enable Windows VT processing in TUI, and add real Windows captures.

## [0.1.0] - 2026-05-01

- Initial release of `hudpill` with Win32 GDI floating pill, cross-OS ANSI TUI, local NDJSON IPC, and Claude Code hooks.
