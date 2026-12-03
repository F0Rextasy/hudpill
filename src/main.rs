mod actions;
mod cli;
mod doctor;
mod hooks;
mod ipc;
mod protocol;
mod state;
mod ui;

use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Result};
use clap::Parser;

use crate::actions::find_terminal_ancestor_pid;
use crate::cli::{Cli, Command, HookAction};
use crate::doctor::{format_doctor_report, run_doctor};
use crate::hooks::{default_hook_path, hook_target_name, install_hooks, uninstall_hooks};
use crate::ipc::{
    bind_ipc_listener, load_client_token, load_or_create_token, send_request,
    send_request_with_timeout, send_request_with_timeouts, serve_ipc_listener, spawn_ipc_server,
    IpcConfig,
};
use crate::protocol::{
    format_claude_permission_decision, is_claude_permission_request, parse_claude_hook_json,
    AgentEvent, AgentState, RpcRequest,
};
use crate::state::HudState;

const CLAUDE_HOOK_CONNECT_TIMEOUT: Duration = Duration::from_millis(100);

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {:#}", err);
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        None => {
            let token = load_or_create_token(cli.token.as_deref())?;
            let state = Arc::new(Mutex::new(HudState::default()));

            if cli.tui {
                let cfg = IpcConfig {
                    token,
                    allow_kill: cli.allow_kill,
                    allow_non_loopback: cli.allow_non_loopback,
                    sound: cli.sound,
                    on_change: None,
                };
                let bound = spawn_ipc_server(&cli.addr, Arc::clone(&state), cfg)?;
                ui::tui::run_tui(&bound, state)?;
            } else {
                #[cfg(windows)]
                {
                    let cfg = IpcConfig {
                        token,
                        allow_kill: cli.allow_kill,
                        allow_non_loopback: cli.allow_non_loopback,
                        sound: cli.sound,
                        on_change: Some(Arc::new(ui::win32_pill::notify_redraw)),
                    };
                    let _bound = spawn_ipc_server(&cli.addr, Arc::clone(&state), cfg)?;
                    ui::win32_pill::run_win32_pill(state)?;
                }
                #[cfg(not(windows))]
                {
                    let cfg = IpcConfig {
                        token,
                        allow_kill: cli.allow_kill,
                        allow_non_loopback: cli.allow_non_loopback,
                        sound: cli.sound,
                        on_change: None,
                    };
                    let bound = spawn_ipc_server(&cli.addr, Arc::clone(&state), cfg)?;
                    ui::tui::run_tui(&bound, state)?;
                }
            }
        }
        Some(Command::Daemon) => {
            let token = load_or_create_token(cli.token.as_deref())?;
            let state = Arc::new(Mutex::new(HudState::default()));
            let cfg = Arc::new(IpcConfig {
                token,
                allow_kill: cli.allow_kill,
                allow_non_loopback: cli.allow_non_loopback,
                sound: cli.sound,
                on_change: None,
            });
            let (listener, bound) = bind_ipc_listener(&cli.addr, &cfg)?;
            println!("hudpill daemon listening on {}", bound);
            // Run accept loop directly on the main thread (no wasted sleeping thread)
            serve_ipc_listener(listener, state, cfg);
        }
        Some(Command::Emit {
            agent,
            session,
            state,
            repo,
            tool,
            msg,
            tokens_in,
            tokens_out,
            cost_usd,
            pid,
            from_claude_hook,
            wait_approval,
            approval_timeout_secs,
        }) => {
            if from_claude_hook {
                // Fail-open silently so Claude Code never stalls or errors if hudpill is offline
                let Ok(token) = load_client_token(cli.token.as_deref()) else {
                    return Ok(());
                };
                let mut raw = String::new();
                if io::stdin().read_to_string(&mut raw).is_err() {
                    return Ok(());
                }
                let Ok(mut parsed) = parse_claude_hook_json(&raw) else {
                    return Ok(());
                };
                parsed.pid = pid.or_else(find_terminal_ancestor_pid);

                if wait_approval && is_claude_permission_request(&raw) {
                    let io_timeout = Duration::from_secs(approval_timeout_secs.saturating_add(5));
                    if let Ok(resp) = send_request_with_timeouts(
                        &cli.addr,
                        &token,
                        &RpcRequest::RequestApproval {
                            event: parsed,
                            timeout_secs: approval_timeout_secs,
                        },
                        CLAUDE_HOOK_CONNECT_TIMEOUT,
                        io_timeout,
                    ) {
                        if resp.ok {
                            if let Some(decision) = resp.decision {
                                let json = format_claude_permission_decision(
                                    decision.allow,
                                    decision.reason.as_deref(),
                                );
                                println!("{}", json);
                            }
                        }
                    }
                    // Fail open cleanly (exit 0, no stdout) on offline daemon or timeout
                    return Ok(());
                }

                let _ = send_request_with_timeout(
                    &cli.addr,
                    &token,
                    &RpcRequest::Emit { event: parsed },
                    CLAUDE_HOOK_CONNECT_TIMEOUT,
                );
                return Ok(());
            }

            let token = load_client_token(cli.token.as_deref())?;
            let resolved_pid = pid.or_else(find_terminal_ancestor_pid);
            let agent_state: AgentState = state.into();
            let event = AgentEvent {
                agent,
                session,
                state: agent_state,
                repo,
                tool,
                msg,
                tokens_in,
                tokens_out,
                cost_usd,
                pid: resolved_pid,
                cumulative_usage: false,
            };

            if wait_approval && agent_state == AgentState::NeedsApproval {
                let io_timeout = Duration::from_secs(approval_timeout_secs.saturating_add(5));
                let resp = send_request_with_timeouts(
                    &cli.addr,
                    &token,
                    &RpcRequest::RequestApproval {
                        event,
                        timeout_secs: approval_timeout_secs,
                    },
                    Duration::from_secs(2),
                    io_timeout,
                )?;
                if !resp.ok {
                    bail!(
                        "{}",
                        resp.message
                            .unwrap_or_else(|| "approval request failed".into())
                    );
                }
                if let Some(decision) = resp.decision {
                    println!("{}", serde_json::to_string(&decision)?);
                }
                return Ok(());
            }

            let resp = send_request(&cli.addr, &token, &RpcRequest::Emit { event })?;
            if !resp.ok {
                bail!("{}", resp.message.unwrap_or_else(|| "emit failed".into()));
            }
        }
        Some(Command::Approve { session, reason }) => {
            let token = load_client_token(cli.token.as_deref())?;
            let resp = send_request(
                &cli.addr,
                &token,
                &RpcRequest::ResolveApproval {
                    session,
                    allow: true,
                    reason,
                },
            )?;
            if let Some(m) = resp.message {
                println!("{}", m);
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Some(Command::Deny { session, reason }) => {
            let token = load_client_token(cli.token.as_deref())?;
            let resp = send_request(
                &cli.addr,
                &token,
                &RpcRequest::ResolveApproval {
                    session,
                    allow: false,
                    reason,
                },
            )?;
            if let Some(m) = resp.message {
                println!("{}", m);
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Some(Command::Status { json }) => {
            let token = load_client_token(cli.token.as_deref())?;
            let resp = send_request(&cli.addr, &token, &RpcRequest::Status)?;
            if !resp.ok {
                bail!("{}", resp.message.unwrap_or_else(|| "status failed".into()));
            }
            let snap = resp
                .snapshot
                .ok_or_else(|| anyhow::anyhow!("hudpill returned empty snapshot"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&snap)?);
            } else {
                println!("{}", snap.headline);
                println!(
                    "Active: {} · Tokens: {} · Est. Cost: ${:.2}",
                    snap.active_count, snap.total_tokens, snap.total_cost_usd
                );
            }
        }
        Some(Command::Clear { session }) => {
            let token = load_client_token(cli.token.as_deref())?;
            let resp = send_request(&cli.addr, &token, &RpcRequest::Clear { session })?;
            if let Some(m) = resp.message {
                println!("{}", m);
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Some(Command::Kill { session }) => {
            let token = load_client_token(cli.token.as_deref())?;
            let resp = send_request(&cli.addr, &token, &RpcRequest::Kill { session })?;
            if let Some(m) = resp.message {
                println!("{}", m);
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Some(Command::Hook { action }) => match action {
            HookAction::Install { target, settings } => {
                let path = match settings {
                    Some(p) => p,
                    None => default_hook_path(target)?,
                };
                let added = install_hooks(target, &path)?;
                println!(
                    "Installed {} {} hook(s) in {} (original backup preserved as .bak)",
                    added,
                    hook_target_name(target),
                    path.display()
                );
            }
            HookAction::Uninstall { target, settings } => {
                let path = match settings {
                    Some(p) => p,
                    None => default_hook_path(target)?,
                };
                let removed = uninstall_hooks(target, &path)?;
                println!(
                    "Removed {} hudpill {} hook(s) from {}",
                    removed,
                    hook_target_name(target),
                    path.display()
                );
            }
        },
        Some(Command::Doctor { json }) => {
            let report = run_doctor(&cli.addr, cli.token.as_deref());
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", format_doctor_report(&report));
            }
        }
    }

    Ok(())
}
