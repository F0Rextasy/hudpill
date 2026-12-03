use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::actions::{kill_pid, notify_alert};
use crate::protocol::{RpcEnvelope, RpcRequest, RpcResponse};
use crate::state::{lock_state, HudState};

pub const MAX_IPC_FRAME_BYTES: usize = 64 * 1024;
const MAX_IPC_RESPONSE_BYTES: usize = 256 * 1024;
const WORKER_POOL_SIZE: usize = 12;
const WORKER_QUEUE_CAPACITY: usize = 64;
const MAX_PENDING_WAITERS: usize = 32;
const MAX_APPROVAL_TIMEOUT_SECS: u64 = 600;

static ACTIVE_APPROVAL_WAITERS: AtomicUsize = AtomicUsize::new(0);

pub struct IpcConfig {
    pub token: String,
    pub allow_kill: bool,
    pub allow_non_loopback: bool,
    pub sound: bool,
    pub on_change: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub fn default_token_path() -> Result<PathBuf> {
    let home =
        std::env::home_dir().context("Could not determine home directory for ~/.hudpill/token")?;
    Ok(home.join(".hudpill").join("token"))
}

/// Load existing bearer token from `override_token` or `~/.hudpill/token`,
/// creating a fresh 32-byte random hex token (`0600` on Unix) if none exists.
pub fn load_or_create_token(override_token: Option<&str>) -> Result<String> {
    if let Some(tok) = override_token.map(str::trim).filter(|t| !t.is_empty()) {
        return Ok(tok.to_string());
    }
    let path = default_token_path()?;
    load_or_create_token_at(&path)
}

pub fn load_or_create_token_at(path: &Path) -> Result<String> {
    if path.is_file() {
        let existing = fs::read_to_string(path)
            .with_context(|| format!("Failed to read token file {}", path.display()))?;
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    let token = generate_random_token()?;
    write_token_file(path, &token)?;
    Ok(token)
}

/// Read the client bearer token from `override_token` or `~/.hudpill/token`.
pub fn load_client_token(override_token: Option<&str>) -> Result<String> {
    if let Some(tok) = override_token.map(str::trim).filter(|t| !t.is_empty()) {
        return Ok(tok.to_string());
    }
    let path = default_token_path()?;
    let raw = fs::read_to_string(&path).with_context(|| {
        format!(
            "Could not read hudpill bearer token from {} (start `hudpill` first or set HUDPILL_TOKEN)",
            path.display()
        )
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Bearer token file {} is empty", path.display());
    }
    Ok(trimmed.to_string())
}

pub fn generate_random_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    fill_random_bytes(&mut bytes)?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{:02x}", b);
    }
    Ok(hex)
}

#[cfg(windows)]
fn fill_random_bytes(buf: &mut [u8]) -> Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };

    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        bail!("BCryptGenRandom failed with NTSTATUS 0x{:08x}", status);
    }
    Ok(())
}

#[cfg(not(windows))]
fn fill_random_bytes(buf: &mut [u8]) -> Result<()> {
    let mut f = fs::File::open("/dev/urandom").context("Failed to open /dev/urandom")?;
    f.read_exact(buf)
        .context("Failed to read 32 random bytes from /dev/urandom")?;
    Ok(())
}

fn write_token_file(path: &Path, token: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(token.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }

    #[cfg(not(windows))]
    #[cfg(not(unix))]
    {
        fs::write(path, format!("{}\n", token))?;
    }

    #[cfg(windows)]
    {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)?;
        f.write_all(token.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }

    Ok(())
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn is_loopback_addr(addr: &str) -> bool {
    let Ok(iter) = addr.to_socket_addrs() else {
        return false;
    };
    let resolved: Vec<_> = iter.collect();
    !resolved.is_empty() && resolved.iter().all(|sa| sa.ip().is_loopback())
}

pub fn validate_bind_addr(addr: &str, allow_non_loopback: bool, token: &str) -> Result<()> {
    let resolved: Vec<_> = addr
        .to_socket_addrs()
        .with_context(|| format!("Invalid IPC bind address '{}'", addr))?
        .collect();
    if resolved.is_empty() {
        bail!("Could not resolve IPC bind address '{}'", addr);
    }
    let all_loopback = resolved.iter().all(|sa| sa.ip().is_loopback());
    if !all_loopback {
        if !allow_non_loopback {
            bail!(
                "Refusing to bind non-loopback address '{}' without --allow-non-loopback",
                addr
            );
        }
        if token.trim().is_empty() {
            bail!(
                "Refusing to bind non-loopback address '{}' without a bearer token",
                addr
            );
        }
    }
    Ok(())
}

/// Validate address policy and bind a local TCP IPC listener.
pub fn bind_ipc_listener(addr: &str, cfg: &IpcConfig) -> Result<(TcpListener, String)> {
    validate_bind_addr(addr, cfg.allow_non_loopback, &cfg.token)?;
    let listener = TcpListener::bind(addr)
        .with_context(|| format!("Failed to bind hudpill IPC server on {}", addr))?;
    let bound = listener.local_addr()?.to_string();
    Ok((listener, bound))
}

/// Run the bounded-pool IPC accept loop on the current thread (used by `hudpill daemon`).
pub fn serve_ipc_listener(listener: TcpListener, state: Arc<Mutex<HudState>>, cfg: Arc<IpcConfig>) {
    let (tx, rx) = mpsc::sync_channel::<TcpStream>(WORKER_QUEUE_CAPACITY);
    let rx = Arc::new(Mutex::new(rx));

    for _ in 0..WORKER_POOL_SIZE {
        let worker_rx = Arc::clone(&rx);
        let worker_state = Arc::clone(&state);
        let worker_cfg = Arc::clone(&cfg);
        thread::spawn(move || loop {
            let stream = {
                let guard = worker_rx.lock().unwrap_or_else(|p| p.into_inner());
                guard.recv()
            };
            match stream {
                Ok(s) => {
                    let _ = handle_client(s, &worker_state, &worker_cfg);
                }
                Err(_) => break,
            }
        });
    }

    for incoming in listener.incoming() {
        let Ok(stream) = incoming else { continue };
        // Non-blocking enqueue: drop excess connections under flood instead of spawning unbounded threads
        let _ = tx.try_send(stream);
    }
}

/// Bind and spawn the background NDJSON TCP IPC server (used by GUI / TUI modes).
pub fn spawn_ipc_server(addr: &str, state: Arc<Mutex<HudState>>, cfg: IpcConfig) -> Result<String> {
    let (listener, bound) = bind_ipc_listener(addr, &cfg)?;
    let cfg = Arc::new(cfg);
    thread::spawn(move || serve_ipc_listener(listener, state, cfg));
    Ok(bound)
}

fn handle_client(
    mut stream: TcpStream,
    state: &Arc<Mutex<HudState>>,
    cfg: &Arc<IpcConfig>,
) -> Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut raw_buf = Vec::new();
    {
        let mut reader = BufReader::new(&stream).take((MAX_IPC_FRAME_BYTES + 1) as u64);
        reader.read_until(b'\n', &mut raw_buf)?;
    }

    if raw_buf.len() > MAX_IPC_FRAME_BYTES {
        let resp = RpcResponse::err(
            format!("Request exceeds {} byte frame limit", MAX_IPC_FRAME_BYTES),
            None,
        );
        write_response(&mut stream, &resp)?;
        return Ok(());
    }

    let line = match String::from_utf8(raw_buf) {
        Ok(s) => s,
        Err(_) => {
            let resp = RpcResponse::err("Invalid UTF-8 in IPC request", None);
            write_response(&mut stream, &resp)?;
            return Ok(());
        }
    };

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(());
    }

    let envelope = match serde_json::from_str::<RpcEnvelope>(trimmed) {
        Ok(env) => env,
        Err(e) => {
            let resp = RpcResponse::err(format!("Invalid IPC request: {}", e), None);
            write_response(&mut stream, &resp)?;
            return Ok(());
        }
    };

    if !constant_time_eq(&envelope.token, &cfg.token) {
        let resp = RpcResponse::err("Unauthorized: invalid or missing bearer token", None);
        write_response(&mut stream, &resp)?;
        return Ok(());
    }

    let mut mutated = false;
    let mut alert_info: Option<(crate::protocol::AgentState, String)> = None;
    let response = match envelope.request {
        RpcRequest::Emit { event } => {
            let mut guard = lock_state(state);
            let alerted = guard.apply_event(event);
            let snap = guard.snapshot();
            if let Some(st) = alerted {
                alert_info = Some((st, snap.headline.clone()));
            }
            mutated = true;
            RpcResponse::ok(None, Some(snap))
        }
        RpcRequest::RequestApproval {
            event,
            timeout_secs,
        } => {
            let current_waiters = ACTIVE_APPROVAL_WAITERS.fetch_add(1, Ordering::AcqRel);
            if current_waiters >= MAX_PENDING_WAITERS {
                ACTIVE_APPROVAL_WAITERS.fetch_sub(1, Ordering::AcqRel);
                let resp = RpcResponse::err("Too many concurrent approval waiters", None);
                write_response(&mut stream, &resp)?;
                return Ok(());
            }

            let clamped_secs = timeout_secs.clamp(1, MAX_APPROVAL_TIMEOUT_SECS);
            let (session_key, rx, alerted, headline) = {
                let mut guard = lock_state(state);
                let (key, rx, alerted) = guard.register_approval(event);
                let headline = guard.snapshot().headline;
                (key, rx, alerted, headline)
            };

            if let Some(cb) = &cfg.on_change {
                cb();
            }
            if let Some(st) = alerted {
                notify_alert(st, &headline, cfg.sound);
            }

            // Offload blocking wait to a bounded waiter thread so the fixed IPC worker pool
            // can never starve `ResolveApproval`, `Status`, or `Emit` calls.
            let wait_state = Arc::clone(state);
            let wait_cfg = Arc::clone(cfg);
            thread::spawn(move || {
                struct WaiterGuard;
                impl Drop for WaiterGuard {
                    fn drop(&mut self) {
                        ACTIVE_APPROVAL_WAITERS.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _waiter_guard = WaiterGuard;

                let wait_result = rx.recv_timeout(Duration::from_secs(clamped_secs));
                let resp = match wait_result {
                    Ok(decision) => {
                        let snap = lock_state(&wait_state).snapshot();
                        RpcResponse {
                            ok: true,
                            message: Some(if decision.allow {
                                "Approved".into()
                            } else {
                                "Denied".into()
                            }),
                            snapshot: Some(snap),
                            decision: Some(decision),
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let snap = {
                            let mut guard = lock_state(&wait_state);
                            guard.expire_approval(&session_key);
                            guard.snapshot()
                        };
                        if let Some(cb) = &wait_cfg.on_change {
                            cb();
                        }
                        RpcResponse {
                            ok: true,
                            message: Some("Approval timed out (fail-open)".into()),
                            snapshot: Some(snap),
                            decision: None,
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let snap = lock_state(&wait_state).snapshot();
                        RpcResponse {
                            ok: true,
                            message: Some("Approval cancelled".into()),
                            snapshot: Some(snap),
                            decision: None,
                        }
                    }
                };
                let _ = write_response(&mut stream, &resp);
            });
            return Ok(());
        }
        RpcRequest::ResolveApproval {
            session,
            allow,
            reason,
        } => {
            let mut guard = lock_state(state);
            let res = guard.resolve_approval(&session, allow, reason);
            let snap = guard.snapshot();
            if res.resolved {
                mutated = true;
                let verb = if allow { "Approved" } else { "Denied" };
                let msg = if res.waiters_notified > 0 {
                    format!(
                        "{} session '{}' (notified {} waiting hook(s))",
                        verb, session, res.waiters_notified
                    )
                } else {
                    format!("{} session '{}'", verb, session)
                };
                RpcResponse::ok(Some(msg), Some(snap))
            } else {
                RpcResponse::err(
                    format!("No pending approval found for session '{}'", session),
                    Some(snap),
                )
            }
        }
        RpcRequest::Status => {
            let mut guard = lock_state(state);
            if guard.evict_expired_done() > 0 {
                mutated = true;
            }
            RpcResponse::ok(None, Some(guard.snapshot()))
        }
        RpcRequest::Clear { session } => {
            let mut guard = lock_state(state);
            let removed = guard.clear(session.as_deref());
            mutated = removed > 0;
            RpcResponse::ok(
                Some(format!("Cleared {} session(s)", removed)),
                Some(guard.snapshot()),
            )
        }
        RpcRequest::Kill { session } => {
            if !cfg.allow_kill {
                RpcResponse::err(
                    "Panic Kill is disabled by default; restart hudpill with --allow-kill to enable",
                    None,
                )
            } else {
                // Copy PID and drop mutex BEFORE OS process termination
                let pid_opt = {
                    let guard = lock_state(state);
                    guard.session_pid(&session)
                };
                match pid_opt {
                    Some(pid) => match kill_pid(pid) {
                        Ok(()) => {
                            let mut guard = lock_state(state);
                            guard.clear(Some(&session));
                            mutated = true;
                            RpcResponse::ok(
                                Some(format!("Terminated PID {} ({})", pid, session)),
                                Some(guard.snapshot()),
                            )
                        }
                        Err(e) => {
                            let guard = lock_state(state);
                            RpcResponse::err(
                                format!("Failed to kill PID {}: {}", pid, e),
                                Some(guard.snapshot()),
                            )
                        }
                    },
                    None => {
                        let guard = lock_state(state);
                        RpcResponse::err(
                            format!("No PID tracked for session '{}'", session),
                            Some(guard.snapshot()),
                        )
                    }
                }
            }
        }
    };

    if mutated {
        if let Some(cb) = &cfg.on_change {
            cb();
        }
    }
    if let Some((st, headline)) = alert_info {
        notify_alert(st, &headline, cfg.sound);
    }

    write_response(&mut stream, &response)?;
    Ok(())
}

fn write_response(stream: &mut TcpStream, response: &RpcResponse) -> Result<()> {
    let mut payload = serde_json::to_string(response)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// Send a single authenticated NDJSON RPC request with explicit connect and read/write timeouts.
pub fn send_request_with_timeouts(
    addr: &str,
    token: &str,
    req: &RpcRequest,
    connect_timeout: Duration,
    io_timeout: Duration,
) -> Result<RpcResponse> {
    let sock_addr = addr
        .to_socket_addrs()
        .with_context(|| format!("Invalid hudpill IPC address '{}'", addr))?
        .next()
        .with_context(|| format!("Could not resolve hudpill IPC address '{}'", addr))?;

    let mut stream =
        TcpStream::connect_timeout(&sock_addr, connect_timeout).with_context(|| {
            format!(
                "Could not connect to hudpill at {} (is `hudpill` running?)",
                addr
            )
        })?;
    let _ = stream.set_read_timeout(Some(io_timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let envelope = RpcEnvelope {
        token: token.to_string(),
        request: req.clone(),
    };
    let mut line = serde_json::to_string(&envelope)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut resp_buf = Vec::new();
    let mut reader = BufReader::new(stream).take(MAX_IPC_RESPONSE_BYTES as u64);
    reader.read_until(b'\n', &mut resp_buf)?;
    let resp_str = String::from_utf8(resp_buf).context("Invalid UTF-8 in IPC response")?;
    let resp: RpcResponse = serde_json::from_str(resp_str.trim())
        .context("Failed to parse IPC response from hudpill")?;
    Ok(resp)
}

/// Send a single authenticated NDJSON RPC request with an explicit connect timeout (3s I/O timeout).
pub fn send_request_with_timeout(
    addr: &str,
    token: &str,
    req: &RpcRequest,
    connect_timeout: Duration,
) -> Result<RpcResponse> {
    send_request_with_timeouts(addr, token, req, connect_timeout, Duration::from_secs(3))
}

pub fn send_request(addr: &str, token: &str, req: &RpcRequest) -> Result<RpcResponse> {
    send_request_with_timeout(addr, token, req, Duration::from_secs(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_persists_and_validates_32_byte_hex_token() {
        let dir = std::env::temp_dir().join(format!("hudpill-tok-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("token");

        let t1 = load_or_create_token_at(&path).unwrap();
        assert_eq!(t1.len(), 64);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));

        // Reload returns identical token
        let t2 = load_or_create_token_at(&path).unwrap();
        assert_eq!(t1, t2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn constant_time_eq_rejects_mismatches_and_wrong_lengths() {
        assert!(constant_time_eq("abcdef1234", "abcdef1234"));
        assert!(!constant_time_eq("abcdef1234", "abcdef1235"));
        assert!(!constant_time_eq("short", "longer"));
    }

    #[test]
    fn refuses_non_loopback_without_opt_in_and_token() {
        assert!(validate_bind_addr("127.0.0.1:47821", false, "tok").is_ok());
        assert!(validate_bind_addr("0.0.0.0:47821", false, "tok").is_err());
        assert!(validate_bind_addr("0.0.0.0:47821", true, "").is_err());
        assert!(validate_bind_addr("0.0.0.0:47821", true, "secret-token").is_ok());
    }

    #[test]
    fn kill_pid_rejects_pid_zero_one_and_self() {
        assert!(kill_pid(0).is_err());
        assert!(kill_pid(1).is_err());
        assert!(kill_pid(std::process::id()).is_err());
    }
}
