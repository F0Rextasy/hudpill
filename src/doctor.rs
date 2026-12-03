use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::hooks::{all_hook_targets, default_hook_path_in_home, inspect_hooks, HookStatus};
use crate::ipc::{default_token_path, is_loopback_addr, send_request_with_timeout};
use crate::protocol::RpcRequest;

#[derive(Debug, Clone, Serialize)]
pub struct TokenCheck {
    pub source: String,
    pub path: Option<String>,
    pub exists: bool,
    pub permissions_ok: bool,
    pub mode_octal: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct IpcCheck {
    pub addr: String,
    pub is_loopback: bool,
    pub reachable: bool,
    pub active_sessions: Option<usize>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub ui_mode: String,
    pub token: TokenCheck,
    pub ipc: IpcCheck,
    pub hooks: Vec<HookStatus>,
    pub overall_ok: bool,
}

pub fn platform_ui_mode() -> &'static str {
    #[cfg(windows)]
    {
        "Native Win32 floating pill + expandable drawer + system tray (or --tui)"
    }
    #[cfg(target_os = "macos")]
    {
        "Interactive ANSI TUI + macOS osascript focus/notification helpers"
    }
    #[cfg(target_os = "linux")]
    {
        "Interactive ANSI TUI + Linux notify-send/wmctrl helpers"
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        "Interactive ANSI TUI"
    }
}

pub fn run_doctor(addr: &str, token_override: Option<&str>) -> DoctorReport {
    let home = std::env::home_dir();
    let token_path = default_token_path().ok();
    run_doctor_with_context(addr, token_override, token_path.as_deref(), home.as_deref())
}

pub fn run_doctor_with_context(
    addr: &str,
    token_override: Option<&str>,
    token_path: Option<&Path>,
    home_dir: Option<&Path>,
) -> DoctorReport {
    let (token_check, resolved_token) = inspect_token(token_override, token_path);
    let ipc_check = inspect_ipc(addr, resolved_token.as_deref());

    let hooks = match home_dir {
        Some(home) => all_hook_targets()
            .into_iter()
            .map(|target| {
                let p = default_hook_path_in_home(home, target);
                inspect_hooks(target, &p)
            })
            .collect(),
        None => Vec::new(),
    };

    let overall_ok = token_check.permissions_ok && ipc_check.is_loopback;

    DoctorReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        ui_mode: platform_ui_mode().to_string(),
        token: token_check,
        ipc: ipc_check,
        hooks,
        overall_ok,
    }
}

fn inspect_token(
    override_token: Option<&str>,
    token_path: Option<&Path>,
) -> (TokenCheck, Option<String>) {
    if let Some(tok) = override_token.map(str::trim).filter(|t| !t.is_empty()) {
        return (
            TokenCheck {
                source: "env/flag".to_string(),
                path: token_path.map(|p| p.display().to_string()),
                exists: true,
                permissions_ok: true,
                mode_octal: None,
                detail: "Using bearer token from --token / HUDPILL_TOKEN".to_string(),
            },
            Some(tok.to_string()),
        );
    }

    let Some(path) = token_path else {
        return (
            TokenCheck {
                source: "file".to_string(),
                path: None,
                exists: false,
                permissions_ok: false,
                mode_octal: None,
                detail: "Could not resolve ~/.hudpill/token path".to_string(),
            },
            None,
        );
    };

    if !path.is_file() {
        return (
            TokenCheck {
                source: "file".to_string(),
                path: Some(path.display().to_string()),
                exists: false,
                permissions_ok: true,
                mode_octal: None,
                detail: "Token file not created yet (created automatically when `hudpill` starts)"
                    .to_string(),
            },
            None,
        );
    }

    let raw = fs::read_to_string(path).ok();
    let token_val = raw
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    #[cfg(unix)]
    let (permissions_ok, mode_octal, perm_note) = {
        use std::os::unix::fs::PermissionsExt;
        match fs::metadata(path) {
            Ok(meta) => {
                let mode = meta.permissions().mode() & 0o777;
                let ok = (mode & 0o077) == 0;
                let note = if ok {
                    format!("mode {:04o} (private)", mode)
                } else {
                    format!("mode {:04o} is too permissive (run `chmod 600`)", mode)
                };
                (ok, Some(format!("{:04o}", mode)), note)
            }
            Err(_) => (false, None, "failed to read file permissions".to_string()),
        }
    };

    #[cfg(not(unix))]
    let (permissions_ok, mode_octal, perm_note) = (
        token_val.is_some(),
        None,
        if token_val.is_some() {
            "user profile file present".to_string()
        } else {
            "token file is empty".to_string()
        },
    );

    let detail = if token_val.is_some() {
        format!("Bearer token ready ({})", perm_note)
    } else {
        format!("Bearer token file empty or unreadable ({})", perm_note)
    };

    (
        TokenCheck {
            source: "file".to_string(),
            path: Some(path.display().to_string()),
            exists: true,
            permissions_ok: permissions_ok && token_val.is_some(),
            mode_octal,
            detail,
        },
        token_val,
    )
}

fn inspect_ipc(addr: &str, token: Option<&str>) -> IpcCheck {
    let is_loopback = is_loopback_addr(addr);
    let Some(tok) = token else {
        return IpcCheck {
            addr: addr.to_string(),
            is_loopback,
            reachable: false,
            active_sessions: None,
            detail: "Skipped live ping (no bearer token available yet)".to_string(),
        };
    };

    match send_request_with_timeout(addr, tok, &RpcRequest::Status, Duration::from_millis(250)) {
        Ok(resp) if resp.ok => {
            let active = resp.snapshot.as_ref().map(|s| s.active_count).unwrap_or(0);
            IpcCheck {
                addr: addr.to_string(),
                is_loopback,
                reachable: true,
                active_sessions: Some(active),
                detail: format!("Daemon reachable ({} active session(s))", active),
            }
        }
        Ok(resp) => IpcCheck {
            addr: addr.to_string(),
            is_loopback,
            reachable: false,
            active_sessions: None,
            detail: format!(
                "Daemon responded with error: {}",
                resp.message.unwrap_or_else(|| "unknown error".into())
            ),
        },
        Err(_) => IpcCheck {
            addr: addr.to_string(),
            is_loopback,
            reachable: false,
            active_sessions: None,
            detail: "Daemon offline (start with `hudpill` or `hudpill daemon`)".to_string(),
        },
    }
}

pub fn format_doctor_report(report: &DoctorReport) -> String {
    let mut out = String::new();
    use std::fmt::Write as _;

    let _ = writeln!(
        out,
        "hudpill doctor v{} ({}/{})",
        report.version, report.os, report.arch
    );
    let _ = writeln!(out, "  UI mode : {}", report.ui_mode);

    let tok_tag = if report.token.permissions_ok {
        "[OK]"
    } else {
        "[WARN]"
    };
    let _ = writeln!(
        out,
        "  {} Token : {} ({})",
        tok_tag,
        report.token.detail,
        report.token.path.as_deref().unwrap_or("n/a")
    );

    let ipc_tag = if report.ipc.reachable {
        "[OK]"
    } else if report.ipc.is_loopback {
        "[INFO]"
    } else {
        "[WARN]"
    };
    let _ = writeln!(
        out,
        "  {} IPC   : {} @ {} (loopback: {})",
        ipc_tag, report.ipc.detail, report.ipc.addr, report.ipc.is_loopback
    );

    let _ = writeln!(out, "  Hooks   :");
    for h in &report.hooks {
        let tag = if h.installed {
            "[INSTALLED]"
        } else {
            "[not set]  "
        };
        let _ = writeln!(
            out,
            "    {} {:<8} ({} hook(s)) {}",
            tag, h.agent, h.hook_count, h.path
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::HookTarget;
    use crate::hooks::install_hooks;

    #[test]
    fn doctor_reports_token_ipc_and_installed_hooks_in_temp_home() {
        let dir = std::env::temp_dir().join(format!("hudpill-doctor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let claude_path = default_hook_path_in_home(&dir, HookTarget::Claude);
        install_hooks(HookTarget::Claude, &claude_path).unwrap();
        let cursor_path = default_hook_path_in_home(&dir, HookTarget::Cursor);
        install_hooks(HookTarget::Cursor, &cursor_path).unwrap();

        let tok_path = dir.join(".hudpill").join("token");
        fs::create_dir_all(tok_path.parent().unwrap()).unwrap();
        fs::write(&tok_path, "deadbeef\n").unwrap();

        let report = run_doctor_with_context("127.0.0.1:1", None, Some(&tok_path), Some(&dir));
        assert!(report.ipc.is_loopback);
        assert!(!report.ipc.reachable);
        assert!(report.token.exists);
        assert_eq!(report.hooks.len(), 5);
        assert!(report
            .hooks
            .iter()
            .any(|h| h.agent == "claude" && h.installed && h.hook_count == 7));
        assert!(report
            .hooks
            .iter()
            .any(|h| h.agent == "cursor" && h.installed && h.hook_count == 3));

        let rendered = format_doctor_report(&report);
        assert!(rendered.contains("hudpill doctor v"));
        assert!(rendered.contains("claude"));

        let _ = fs::remove_dir_all(&dir);
    }
}
