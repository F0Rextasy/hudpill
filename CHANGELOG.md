# Changelog

All notable changes to `hudpill` are documented in this file.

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
