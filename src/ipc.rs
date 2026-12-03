use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};

use crate::actions::kill_pid;
use crate::protocol::{RpcRequest, RpcResponse};
use crate::state::HudState;

/// Spawn a background NDJSON TCP IPC server bound to `addr` (e.g. `127.0.0.1:47821`).
/// Returns the actual bound address string (useful when binding `:0` in tests).
pub fn spawn_ipc_server(addr: &str, state: Arc<Mutex<HudState>>) -> Result<String> {
    let listener = TcpListener::bind(addr)
        .with_context(|| format!("Failed to bind hudpill IPC server on {}", addr))?;
    let bound = listener.local_addr()?.to_string();

    thread::spawn(move || {
        for incoming in listener.incoming() {
            let Ok(stream) = incoming else { continue };
            let st = Arc::clone(&state);
            thread::spawn(move || {
                let _ = handle_client(stream, st);
            });
        }
    });

    Ok(bound)
}

fn handle_client(mut stream: TcpStream, state: Arc<Mutex<HudState>>) -> Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        reader.read_line(&mut line)?;
    }

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(());
    }

    let response = match serde_json::from_str::<RpcRequest>(trimmed) {
        Ok(RpcRequest::Emit { event }) => {
            let mut guard = state.lock().expect("hudpill state lock poisoned");
            guard.apply_event(event);
            RpcResponse {
                ok: true,
                message: None,
                snapshot: Some(guard.snapshot()),
            }
        }
        Ok(RpcRequest::Status) => {
            let guard = state.lock().expect("hudpill state lock poisoned");
            RpcResponse {
                ok: true,
                message: None,
                snapshot: Some(guard.snapshot()),
            }
        }
        Ok(RpcRequest::Clear { session }) => {
            let mut guard = state.lock().expect("hudpill state lock poisoned");
            let removed = guard.clear(session.as_deref());
            RpcResponse {
                ok: true,
                message: Some(format!("Cleared {} session(s)", removed)),
                snapshot: Some(guard.snapshot()),
            }
        }
        Ok(RpcRequest::Kill { session }) => {
            let mut guard = state.lock().expect("hudpill state lock poisoned");
            match guard.session_pid(&session) {
                Some(pid) => {
                    let kill_res = kill_pid(pid);
                    guard.clear(Some(&session));
                    match kill_res {
                        Ok(()) => RpcResponse {
                            ok: true,
                            message: Some(format!("Terminated PID {} ({})", pid, session)),
                            snapshot: Some(guard.snapshot()),
                        },
                        Err(e) => RpcResponse {
                            ok: false,
                            message: Some(format!("Failed to kill PID {}: {}", pid, e)),
                            snapshot: Some(guard.snapshot()),
                        },
                    }
                }
                None => RpcResponse {
                    ok: false,
                    message: Some(format!("No PID tracked for session '{}'", session)),
                    snapshot: Some(guard.snapshot()),
                },
            }
        }
        Err(e) => RpcResponse {
            ok: false,
            message: Some(format!("Invalid IPC request: {}", e)),
            snapshot: None,
        },
    };

    let mut payload = serde_json::to_string(&response)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// Send a single NDJSON RPC request to the running `hudpill` instance.
pub fn send_request(addr: &str, req: &RpcRequest) -> Result<RpcResponse> {
    let mut stream = TcpStream::connect(addr).with_context(|| {
        format!(
            "Could not connect to hudpill at {} (is `hudpill` running?)",
            addr
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut resp_line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut resp_line)?;
    let resp: RpcResponse = serde_json::from_str(resp_line.trim())
        .context("Failed to parse IPC response from hudpill")?;
    Ok(resp)
}
