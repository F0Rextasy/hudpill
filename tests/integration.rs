use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;

const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn hudpill_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hudpill"))
}

fn free_local_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

fn spawn_daemon(addr: &str, extra_args: &[&str]) -> Child {
    let mut cmd = Command::new(hudpill_bin());
    cmd.args(["--addr", addr, "--token", TEST_TOKEN]);
    cmd.args(extra_args);
    cmd.arg("daemon")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let daemon = cmd.spawn().expect("failed to spawn hudpill daemon");

    let mut ready = false;
    for _ in 0..40 {
        let out = Command::new(hudpill_bin())
            .args(["--addr", addr, "--token", TEST_TOKEN, "status", "--json"])
            .output()
            .unwrap();
        if out.status.success() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(ready, "hudpill daemon did not become ready on {}", addr);
    daemon
}

#[test]
fn end_to_end_authenticated_daemon_emit_claude_hook_status_clear_and_hooks() {
    let addr = free_local_addr();
    let mut daemon = spawn_daemon(&addr, &[]);

    // 1. Emit Thinking event for claude
    let s1 = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr,
            "--token",
            TEST_TOKEN,
            "emit",
            "--agent",
            "claude",
            "--session",
            "s1",
            "--state",
            "thinking",
            "--repo",
            "mcpdiet",
            "--tokens-in",
            "12000",
            "--tokens-out",
            "3000",
            "--cost-usd",
            "0.08",
        ])
        .status()
        .unwrap();
    assert!(s1.success());

    // 2. Emit higher-priority NeedsApproval event for codex
    let s2 = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr,
            "--token",
            TEST_TOKEN,
            "emit",
            "--agent",
            "codex",
            "--session",
            "s2",
            "--state",
            "needs-approval",
            "--repo",
            "hudpill",
            "--tool",
            "Bash",
            "--msg",
            "Run migration?",
        ])
        .status()
        .unwrap();
    assert!(s2.success());

    // 3. Query status --json and verify priority + cost + tokens
    let status_out = Command::new(hudpill_bin())
        .args(["--addr", &addr, "--token", TEST_TOKEN, "status", "--json"])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let snap: Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(snap["primary_state"], "needs_approval");
    assert_eq!(snap["active_count"], 2);
    assert_eq!(snap["total_tokens"], 15000);
    assert!(snap["headline"].as_str().unwrap().contains("APPROVE"));

    // 4. Pipe real Claude Code Stop hook JSON on stdin via --from-claude-hook
    let mut child = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr,
            "--token",
            TEST_TOKEN,
            "emit",
            "--from-claude-hook",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"hook_event_name":"Stop","session_id":"s2","cwd":"/work/hudpill"}"#)
        .unwrap();
    assert!(child.wait().unwrap().success());

    // Now s2 is Done (excluded from active_count!), so s1 (Thinking) becomes primary!
    let status2 = Command::new(hudpill_bin())
        .args(["--addr", &addr, "--token", TEST_TOKEN, "status", "--json"])
        .output()
        .unwrap();
    let snap2: Value = serde_json::from_slice(&status2.stdout).unwrap();
    assert_eq!(snap2["primary_state"], "thinking");
    assert_eq!(snap2["active_count"], 1);

    // 5. Clear finished sessions (removes s2, keeps s1)
    let clear = Command::new(hudpill_bin())
        .args(["--addr", &addr, "--token", TEST_TOKEN, "clear"])
        .output()
        .unwrap();
    assert!(clear.status.success());
    assert!(String::from_utf8_lossy(&clear.stdout).contains("Cleared 1"));

    let _ = daemon.kill();
    let _ = daemon.wait();

    // 6. Test CLI hook install/uninstall idempotency on temp settings.json (7 events)
    let tmp = std::env::temp_dir().join(format!("hudpill-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let settings = tmp.join("settings.json");

    let inst1 = Command::new(hudpill_bin())
        .args([
            "hook",
            "install",
            "claude",
            "--settings",
            settings.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(inst1.status.success());
    assert!(String::from_utf8_lossy(&inst1.stdout).contains("Installed 7"));

    let inst2 = Command::new(hudpill_bin())
        .args([
            "hook",
            "install",
            "claude",
            "--settings",
            settings.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(inst2.status.success());
    assert!(String::from_utf8_lossy(&inst2.stdout).contains("Installed 0"));

    let uninst = Command::new(hudpill_bin())
        .args([
            "hook",
            "uninstall",
            "claude",
            "--settings",
            settings.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(uninst.status.success());
    assert!(String::from_utf8_lossy(&uninst.stdout).contains("Removed 7"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn rejects_missing_and_invalid_bearer_token() {
    let addr = free_local_addr();
    let mut daemon = spawn_daemon(&addr, &[]);

    // Wrong token via CLI
    let bad = Command::new(hudpill_bin())
        .args(["--addr", &addr, "--token", "wrong-token", "status"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("Unauthorized"));

    // Raw TCP request without token field
    let mut stream = TcpStream::connect(&addr).unwrap();
    stream.write_all(b"{\"cmd\":\"status\"}\n").unwrap();
    stream.flush().unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let resp: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(resp["ok"], false);

    let _ = daemon.kill();
    let _ = daemon.wait();
}

#[test]
fn rejects_oversized_ipc_frame_over_64kib() {
    let addr = free_local_addr();
    let mut daemon = spawn_daemon(&addr, &[]);

    let mut stream = TcpStream::connect(&addr).unwrap();
    let huge = format!(
        "{{\"token\":\"{}\",\"cmd\":\"emit\",\"event\":{{\"agent\":\"a\",\"session\":\"s\",\"state\":\"thinking\",\"msg\":\"{}\"}}}}\n",
        TEST_TOKEN,
        "x".repeat(70 * 1024)
    );
    let _ = stream.write_all(huge.as_bytes());
    let _ = stream.flush();

    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let resp: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(resp["ok"], false);
    assert!(resp["message"].as_str().unwrap().contains("limit"));

    let _ = daemon.kill();
    let _ = daemon.wait();
}

#[test]
fn kill_is_disabled_by_default_and_does_not_clear_session_on_error() {
    let addr = free_local_addr();
    let mut daemon = spawn_daemon(&addr, &[]);

    let emit = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr,
            "--token",
            TEST_TOKEN,
            "emit",
            "--session",
            "protected",
            "--state",
            "thinking",
            "--pid",
            "1",
        ])
        .status()
        .unwrap();
    assert!(emit.success());

    // Default daemon rejects kill
    let kill_out = Command::new(hudpill_bin())
        .args(["--addr", &addr, "--token", TEST_TOKEN, "kill", "protected"])
        .output()
        .unwrap();
    assert!(!kill_out.status.success());
    assert!(String::from_utf8_lossy(&kill_out.stdout).contains("--allow-kill"));

    let _ = daemon.kill();
    let _ = daemon.wait();

    // Even with --allow-kill, pid <= 1 must be rejected and session must NOT be cleared
    let addr2 = free_local_addr();
    let mut daemon2 = spawn_daemon(&addr2, &["--allow-kill"]);
    let emit2 = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr2,
            "--token",
            TEST_TOKEN,
            "emit",
            "--session",
            "protected",
            "--state",
            "thinking",
            "--pid",
            "1",
        ])
        .status()
        .unwrap();
    assert!(emit2.success());

    let kill_out2 = Command::new(hudpill_bin())
        .args(["--addr", &addr2, "--token", TEST_TOKEN, "kill", "protected"])
        .output()
        .unwrap();
    assert!(!kill_out2.status.success());

    // Verify session was NOT cleared on kill error
    let status = Command::new(hudpill_bin())
        .args(["--addr", &addr2, "--token", TEST_TOKEN, "status", "--json"])
        .output()
        .unwrap();
    let snap: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(snap["active_count"], 1);

    let _ = daemon2.kill();
    let _ = daemon2.wait();
}

#[test]
fn emit_from_claude_hook_fails_open_silently_when_daemon_offline() {
    let closed_addr = free_local_addr();
    let mut child = Command::new(hudpill_bin())
        .args([
            "--addr",
            &closed_addr,
            "--token",
            TEST_TOKEN,
            "emit",
            "--from-claude-hook",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(br#"{"hook_event_name":"PreToolUse","session_id":"s1","tool_name":"Bash"}"#)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "claude hook emit must exit 0 when daemon is offline"
    );
    assert!(out.stderr.is_empty());
}

#[test]
fn refuses_non_loopback_bind_by_default() {
    let out = Command::new(hudpill_bin())
        .args(["--addr", "0.0.0.0:0", "--token", TEST_TOKEN, "daemon"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--allow-non-loopback"));
}
