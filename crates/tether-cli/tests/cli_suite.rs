use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Instant;

#[test]
fn test_cli_hook_is_fast_and_exits_zero_when_daemon_down_or_malformed() {
    let bin = env!("CARGO_BIN_EXE_tether");
    let missing_sock = format!("/tmp/tether_missing_{}.sock", std::process::id());

    // Warm up macOS dyld/AMFI cache on first launch of freshly built binary
    let _ = Command::new(bin).arg("--version").output();

    // 1. Valid JSON payload, daemon down -> exits 0 quickly
    let t0 = Instant::now();
    let mut child = Command::new(bin)
        .args(["hook", "--agent", "codex", "--event", "Stop", "--socket", &missing_sock])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"session_id":"cx-1","hook_event_name":"Stop","cwd":"/tmp"}"#)
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(t0.elapsed().as_millis() < 500);

    // 2. Malformed JSON -> exits 0
    let mut child2 = Command::new(bin)
        .args(["hook", "--agent", "codex", "--socket", &missing_sock])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child2.stdin.take().unwrap().write_all(b"{not valid json").unwrap();
    let output2 = child2.wait_with_output().unwrap();
    assert!(output2.status.success());

    // 3. Antigravity hook -> ALWAYS outputs valid JSON `{}` on stdout and exits 0 quickly
    let t1 = Instant::now();
    let mut child3 = Command::new(bin)
        .args(["hook", "--agent", "antigravity", "--event", "Stop", "--socket", &missing_sock])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child3
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"{"conversationId":"ag-conv-1","hookEventName":"Stop","terminationReason":"NO_TOOL_CALL","workspacePaths":["/tmp"]}"#,
        )
        .unwrap();
    let output3 = child3.wait_with_output().unwrap();
    assert!(output3.status.success());
    assert_eq!(String::from_utf8_lossy(&output3.stdout).trim(), "{}");
    assert!(t1.elapsed().as_millis() < 500);
}

#[test]
fn test_cli_version_and_help() {
    let bin = env!("CARGO_BIN_EXE_tether");
    let out = Command::new(bin).arg("--version").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        env!("CARGO_PKG_VERSION")
    );

    let help = Command::new(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("Tether CLI"));
    assert!(help_text.contains("tether milestones"));
}
