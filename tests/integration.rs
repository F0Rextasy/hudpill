use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use serde_json::Value;

fn hudpill_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hudpill"))
}

fn free_local_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

#[test]
fn end_to_end_daemon_emit_claude_hook_status_clear_and_hook_install() {
    let addr = free_local_addr();

    // 1. Start real hudpill daemon on ephemeral port
    let mut daemon = Command::new(hudpill_bin())
        .args(["--addr", &addr, "daemon"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn hudpill daemon");

    // Wait briefly until IPC listener accepts connections
    let mut ready = false;
    for _ in 0..30 {
        let out = Command::new(hudpill_bin())
            .args(["--addr", &addr, "status", "--json"])
            .output()
            .unwrap();
        if out.status.success() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(ready, "hudpill daemon did not become ready on {}", addr);

    // 2. Emit Thinking event for claude
    let s1 = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr,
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

    // 3. Emit higher-priority NeedsApproval event for codex
    let s2 = Command::new(hudpill_bin())
        .args([
            "--addr",
            &addr,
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

    // 4. Query status --json and verify priority + cost + tokens
    let status_out = Command::new(hudpill_bin())
        .args(["--addr", &addr, "status", "--json"])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let snap: Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(snap["primary_state"], "needs_approval");
    assert_eq!(snap["active_count"], 2);
    assert_eq!(snap["total_tokens"], 15000);
    assert!(snap["headline"].as_str().unwrap().contains("APPROVE"));

    // 5. Pipe real Claude Code Stop hook JSON on stdin via --from-claude-hook
    let mut child = Command::new(hudpill_bin())
        .args(["--addr", &addr, "emit", "--from-claude-hook"])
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

    // Now s2 is Done, so s1 (Thinking) becomes primary!
    let status2 = Command::new(hudpill_bin())
        .args(["--addr", &addr, "status", "--json"])
        .output()
        .unwrap();
    let snap2: Value = serde_json::from_slice(&status2.stdout).unwrap();
    assert_eq!(snap2["primary_state"], "thinking");

    // 6. Clear finished sessions (removes s2, keeps s1)
    let clear = Command::new(hudpill_bin())
        .args(["--addr", &addr, "clear"])
        .output()
        .unwrap();
    assert!(clear.status.success());
    assert!(String::from_utf8_lossy(&clear.stdout).contains("Cleared 1"));

    let _ = daemon.kill();
    let _ = daemon.wait();

    // 7. Test CLI hook install/uninstall idempotency on temp settings.json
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
    assert!(String::from_utf8_lossy(&inst1.stdout).contains("Installed 4"));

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
    assert!(String::from_utf8_lossy(&uninst.stdout).contains("Removed 4"));

    let _ = fs::remove_dir_all(&tmp);
}
