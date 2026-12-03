mod actions;
mod cli;
mod hooks;
mod ipc;
mod protocol;
mod state;
mod ui;

use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use clap::Parser;

use crate::cli::{Cli, Command, HookAction, HookTarget};
use crate::hooks::{default_claude_settings_path, install_claude_hooks, uninstall_claude_hooks};
use crate::ipc::{send_request, spawn_ipc_server};
use crate::protocol::{parse_claude_hook_json, AgentEvent, RpcRequest};
use crate::state::HudState;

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
            let state = Arc::new(Mutex::new(HudState::default()));
            let bound = spawn_ipc_server(&cli.addr, Arc::clone(&state))?;
            if cli.tui {
                ui::tui::run_tui(&bound, state)?;
            } else {
                #[cfg(windows)]
                {
                    ui::win32_pill::run_win32_pill(state)?;
                }
                #[cfg(not(windows))]
                {
                    ui::tui::run_tui(&bound, state)?;
                }
            }
        }
        Some(Command::Daemon) => {
            let state = Arc::new(Mutex::new(HudState::default()));
            let bound = spawn_ipc_server(&cli.addr, state)?;
            println!("hudpill daemon listening on {}", bound);
            loop {
                thread::sleep(Duration::from_secs(3600));
            }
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
        }) => {
            let event = if from_claude_hook {
                let mut raw = String::new();
                io::stdin().read_to_string(&mut raw)?;
                let mut parsed = parse_claude_hook_json(&raw)?;
                if pid.is_some() {
                    parsed.pid = pid;
                }
                parsed
            } else {
                AgentEvent {
                    agent,
                    session,
                    state: state.into(),
                    repo,
                    tool,
                    msg,
                    tokens_in,
                    tokens_out,
                    cost_usd,
                    pid,
                }
            };
            let resp = send_request(&cli.addr, &RpcRequest::Emit { event })?;
            if !resp.ok {
                bail!("{}", resp.message.unwrap_or_else(|| "emit failed".into()));
            }
        }
        Some(Command::Status { json }) => {
            let resp = send_request(&cli.addr, &RpcRequest::Status)?;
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
            let resp = send_request(&cli.addr, &RpcRequest::Clear { session })?;
            if let Some(m) = resp.message {
                println!("{}", m);
            }
        }
        Some(Command::Kill { session }) => {
            let resp = send_request(&cli.addr, &RpcRequest::Kill { session })?;
            if let Some(m) = resp.message {
                println!("{}", m);
            }
            if !resp.ok {
                std::process::exit(1);
            }
        }
        Some(Command::Hook { action }) => match action {
            HookAction::Install { target, settings } => match target {
                HookTarget::Claude => {
                    let path = settings.unwrap_or_else(default_claude_settings_path);
                    let added = install_claude_hooks(&path)?;
                    println!(
                        "Installed {} Claude Code hook(s) in {} (backup saved as .bak)",
                        added,
                        path.display()
                    );
                }
            },
            HookAction::Uninstall { target, settings } => match target {
                HookTarget::Claude => {
                    let path = settings.unwrap_or_else(default_claude_settings_path);
                    let removed = uninstall_claude_hooks(&path)?;
                    println!(
                        "Removed {} hudpill hook(s) from {}",
                        removed,
                        path.display()
                    );
                }
            },
        },
    }

    Ok(())
}
