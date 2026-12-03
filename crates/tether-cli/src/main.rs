use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tether_core::adapters::{
    AdapterHub, AntigravityHooksInstaller, CodexHooksInstaller, WindowFocuser,
};
use tether_core::handoff::{
    HandoffExecutor, MacOsEnvironmentMonitor, MacOsNotificationDispatcher, WorkspaceUrlOpener,
};
use tether_core::ipc::{HubService, IpcClient, IpcRequest, IpcServer, McpServer};
use tether_core::storage::TetherStore;

const EXIT_OK: u8 = 0;
const EXIT_ERROR: u8 = 1;
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    ExitCode::from(run_cli(&argv))
}

fn run_cli(argv: &[String]) -> u8 {
    let program_name = argv
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("tether");
    let program_stem = program_name
        .strip_suffix(".exe")
        .or_else(|| program_name.strip_suffix(".EXE"))
        .unwrap_or(program_name);

    if program_stem.eq_ignore_ascii_case("tether-mcp") {
        McpServer::default().run_stdio();
        return EXIT_OK;
    }

    let args = if argv.len() > 1 { &argv[1..] } else { &[] };
    let Some((subcommand, rest)) = args.split_first() else {
        print_usage();
        return EXIT_OK;
    };

    match subcommand.as_str() {
        "hook" => run_hook(rest),
        "mcp" => run_mcp(rest),
        "ping" => run_ping(rest),
        "status" => run_status(rest),
        "list-todos" | "list" => run_list_todos(rest),
        "create" => run_create(rest),
        "bind" => run_bind(rest),
        "report-status" => run_report_status(rest),
        "milestones" | "update-milestones" => run_update_milestones(rest),
        "install-codex-hooks" => run_install_codex_hooks(rest),
        "install-antigravity-hooks" => run_install_antigravity_hooks(rest),
        "import-targets" => run_import_targets(rest),
        "discover-wild" => run_discover_wild(rest),
        "dispatch" => run_dispatch(rest),
        "focus" => run_focus(rest),
        "daemon" => run_daemon(rest),
        "-h" | "--help" | "help" => {
            print_usage();
            EXIT_OK
        }
        "-v" | "--version" | "version" => {
            println!("{}", HubService::PROTOCOL_VERSION);
            EXIT_OK
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            print_usage();
            EXIT_USAGE
        }
    }
}

// MARK: - Non-Blocking Hook Runner (<= 180ms budget, ALWAYS exit 0)

fn run_hook(args: &[String]) -> u8 {
    let deadline = Instant::now() + Duration::from_millis(180);

    let mut agent_flag = "codex".to_string();
    let mut event_flag: Option<String> = None;
    let mut socket_flag: Option<String> = None;

    let mut idx = 0usize;
    while idx < args.len() {
        let arg = &args[idx];
        if arg == "--agent" {
            if idx + 1 < args.len() {
                agent_flag = args[idx + 1].clone();
                idx += 2;
            } else {
                idx += 1;
            }
        } else if arg == "--event" {
            if idx + 1 < args.len() {
                event_flag = Some(args[idx + 1].clone());
                idx += 2;
            } else {
                idx += 1;
            }
        } else if arg == "--socket" {
            if idx + 1 < args.len() {
                socket_flag = Some(args[idx + 1].clone());
                idx += 2;
            } else {
                idx += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--agent=") {
            agent_flag = val.to_string();
            idx += 1;
        } else if let Some(val) = arg.strip_prefix("--event=") {
            event_flag = Some(val.to_string());
            idx += 1;
        } else if let Some(val) = arg.strip_prefix("--socket=") {
            socket_flag = Some(val.to_string());
            idx += 1;
        } else {
            idx += 1;
        }
    }

    let is_antigravity = agent_flag.eq_ignore_ascii_case("antigravity");
    let finish_hook = || -> u8 {
        if is_antigravity {
            // Antigravity hooks contract requires a valid JSON object on stdout
            println!("{{}}");
        }
        EXIT_OK
    };

    let stdin_data = read_bounded_stdin(50, 1_048_576);
    if stdin_data.is_empty() {
        return finish_hook();
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&stdin_data) else {
        return finish_hook();
    };

    let Some(mut event_name) = first_non_empty(&[
        obj.get("hookEventName").and_then(Value::as_str),
        obj.get("hook_event_name").and_then(Value::as_str),
        obj.get("event_name").and_then(Value::as_str),
        obj.get("event").and_then(Value::as_str),
        event_flag.as_deref(),
    ]) else {
        return finish_hook();
    };

    let agy_error = first_non_empty(&[obj.get("error").and_then(Value::as_str)]);
    let agy_term_reason = first_non_empty(&[obj.get("terminationReason").and_then(Value::as_str)]);
    if is_antigravity
        && event_name.eq_ignore_ascii_case("stop")
        && (agy_error.is_some()
            || agy_term_reason
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("ERROR")))
    {
        event_name = "failed".to_string();
    }

    let external_session_id = first_non_empty(&[
        obj.get("conversationId").and_then(Value::as_str),
        obj.get("conversation_id").and_then(Value::as_str),
        obj.get("session_id").and_then(Value::as_str),
        obj.get("thread_id").and_then(Value::as_str),
        obj.get("threadId").and_then(Value::as_str),
        obj.get("sessionId").and_then(Value::as_str),
        obj.get("external_session_id").and_then(Value::as_str),
    ])
    .unwrap_or_else(|| format!("{agent_flag}-unknown"));

    let mut params = Map::new();
    params.insert("agent_type".to_string(), Value::String(agent_flag.to_ascii_lowercase()));
    params.insert("event_name".to_string(), Value::String(event_name.clone()));
    params.insert(
        "external_session_id".to_string(),
        Value::String(external_session_id),
    );

    let first_workspace_path = obj
        .get("workspacePaths")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str);

    if let Some(cwd) = first_non_empty(&[
        obj.get("cwd").and_then(Value::as_str),
        first_workspace_path,
        obj.get("workspace_path").and_then(Value::as_str),
        obj.get("workspacePath").and_then(Value::as_str),
    ]) {
        params.insert("cwd".to_string(), Value::String(cwd));
    }
    if let Some(ssh_host) = first_non_empty(&[
        obj.get("ssh_host").and_then(Value::as_str),
        obj.get("sshHost").and_then(Value::as_str),
    ]) {
        params.insert("ssh_host".to_string(), Value::String(ssh_host));
    }
    let is_stop_event = event_name.eq_ignore_ascii_case("stop")
        || event_name.eq_ignore_ascii_case("turn_done");
    let mut last_msg = first_non_empty(&[
        obj.get("last_assistant_message").and_then(Value::as_str),
        obj.get("turn_done_output_text").and_then(Value::as_str),
        obj.get("message").and_then(Value::as_str),
    ]);
    if last_msg.is_none()
        && is_antigravity
        && is_stop_event
        && deadline.saturating_duration_since(Instant::now()) > Duration::from_millis(60)
    {
        if let Some(tp) = first_non_empty(&[
            obj.get("transcriptPath").and_then(Value::as_str),
            obj.get("transcript_path").and_then(Value::as_str),
        ]) {
            last_msg = extract_last_assistant_reply_from_transcript(&tp);
        }
    }
    if let Some(ref msg) = last_msg {
        params.insert("last_assistant_message".to_string(), Value::String(msg.clone()));
    }

    let tool_name = first_non_empty(&[
        obj.get("tool_name").and_then(Value::as_str),
        obj.get("toolName").and_then(Value::as_str),
        obj.get("toolCall")
            .and_then(|tc| tc.get("name"))
            .and_then(Value::as_str),
    ]);
    let explicit_hint = if is_stop_event {
        first_non_empty(&[
            agy_error.as_deref(),
            obj.get("hint").and_then(Value::as_str),
            last_msg.as_deref(),
            obj.get("notification_type").and_then(Value::as_str),
            obj.get("title").and_then(Value::as_str),
            obj.get("lastUserInput").and_then(Value::as_str),
        ])
    } else {
        first_non_empty(&[
            agy_error.as_deref(),
            obj.get("hint").and_then(Value::as_str),
            obj.get("notification_type").and_then(Value::as_str),
            obj.get("title").and_then(Value::as_str),
            obj.get("lastUserInput").and_then(Value::as_str),
        ])
    };
    if let Some(h) = explicit_hint {
        params.insert("hint".to_string(), Value::String(h));
    } else if let Some(tn) = tool_name {
        params.insert("hint".to_string(), Value::String(format!("Tool: {tn}")));
    }

    if let Some(eid) = first_non_empty(&[
        obj.get("event_id").and_then(Value::as_str),
        obj.get("id").and_then(Value::as_str),
    ]) {
        params.insert("event_id".to_string(), Value::String(eid));
    }
    if let Some(ik) = first_non_empty(&[obj.get("idempotency_key").and_then(Value::as_str)]) {
        params.insert("idempotency_key".to_string(), Value::String(ik));
    }
    if let Some(seq) = obj.get("event_seq").or_else(|| obj.get("seq")) {
        params.insert("event_seq".to_string(), seq.clone());
    }
    if let Some(ts) = obj.get("event_ts").or_else(|| obj.get("timestamp")) {
        params.insert("event_ts".to_string(), ts.clone());
    }
    if let Some(urls) = obj.get("urls") {
        params.insert("urls".to_string(), urls.clone());
    }
    if let Ok(raw_text) = std::str::from_utf8(&stdin_data) {
        params.insert("raw_payload".to_string(), Value::String(raw_text.to_string()));
    }

    let remaining_ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .clamp(10, 180) as u64;

    let req = IpcRequest::new("ingest_hook_event", params);
    if let Ok(resp) = IpcClient::send_sync(&req, socket_flag.as_deref(), remaining_ms) {
        if resp.ok {
            if let Some(ctx) = resp.result.as_ref().and_then(|r| r.get("tether_context")) {
                let should_inject = ctx
                    .get("should_inject")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if should_inject {
                    if let Some(prompt) = ctx
                        .get("context_prompt")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        if is_antigravity {
                            let out = json!({
                                "injectSteps": [
                                    {
                                        "systemMessage": {
                                            "systemMessage": prompt
                                        }
                                    }
                                ]
                            });
                            println!("{out}");
                            return EXIT_OK;
                        } else {
                            let hook_evt_label = event_flag
                                .as_deref()
                                .unwrap_or("UserPromptSubmit");
                            let out = json!({
                                "hookSpecificOutput": {
                                    "hookEventName": hook_evt_label,
                                    "additionalContext": prompt
                                }
                            });
                            println!("{out}");
                            return EXIT_OK;
                        }
                    }
                }
            }
        }
    }
    finish_hook()
}

fn extract_last_assistant_reply_from_transcript(transcript_path: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_TAIL_BYTES: u64 = 131_072;
    const MAX_REPLY_CHARS: usize = 16_384;

    let path = Path::new(transcript_path);
    let mut candidates = Vec::new();
    if path.file_name().and_then(|n| n.to_str()) == Some("transcript_full.jsonl") {
        let compact = path.with_file_name("transcript.jsonl");
        if compact.exists() {
            candidates.push(compact);
        }
    }
    candidates.push(path.to_path_buf());

    for cand in candidates {
        let Ok(mut file) = std::fs::File::open(&cand) else {
            continue;
        };
        let Ok(meta) = file.metadata() else {
            continue;
        };
        let len = meta.len();
        let start = len.saturating_sub(MAX_TAIL_BYTES);
        if file.seek(SeekFrom::Start(start)).is_err() {
            continue;
        }
        let mut buf = Vec::with_capacity((len - start) as usize);
        if file.read_to_end(&mut buf).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        for line in text.lines().rev() {
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let step_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
            if step_type == "USER_INPUT" {
                // Stop scanning so we never return an older turn's reply
                return None;
            }
            let is_assistant = step_type == "PLANNER_RESPONSE"
                || obj
                    .get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r.eq_ignore_ascii_case("assistant"));
            if is_assistant {
                if let Some(content) = obj
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(content.chars().take(MAX_REPLY_CHARS).collect());
                }
            }
        }
    }
    None
}

#[cfg(unix)]
fn read_bounded_stdin(max_wait_ms: u64, max_bytes: usize) -> Vec<u8> {
    if unsafe { libc::isatty(libc::STDIN_FILENO) } != 0 {
        return Vec::new();
    }

    let orig_flags = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_GETFL, 0) };
    if orig_flags >= 0 {
        unsafe {
            libc::fcntl(
                libc::STDIN_FILENO,
                libc::F_SETFL,
                orig_flags | libc::O_NONBLOCK,
            );
        }
    }

    let deadline = Instant::now() + Duration::from_millis(max_wait_ms);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16_384];

    while buf.len() < max_bytes {
        let to_read = chunk.len().min(max_bytes - buf.len());
        let n = unsafe {
            libc::read(
                libc::STDIN_FILENO,
                chunk.as_mut_ptr() as *mut libc::c_void,
                to_read,
            )
        };
        if n > 0 {
            buf.extend_from_slice(&chunk[..n as usize]);
        } else if n == 0 {
            break;
        } else {
            let err = std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO);
            if err == libc::EINTR {
                continue;
            }
            if err == libc::EAGAIN || err == libc::EWOULDBLOCK {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let wait_ms = deadline.duration_since(now).as_millis().max(1) as libc::c_int;
                let mut pfd = libc::pollfd {
                    fd: libc::STDIN_FILENO,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let rc = unsafe { libc::poll(&mut pfd, 1, wait_ms) };
                if rc <= 0 {
                    break;
                }
                continue;
            }
            break;
        }
    }

    if orig_flags >= 0 {
        unsafe {
            libc::fcntl(libc::STDIN_FILENO, libc::F_SETFL, orig_flags);
        }
    }
    buf
}

#[cfg(windows)]
fn read_bounded_stdin(max_wait_ms: u64, max_bytes: usize) -> Vec<u8> {
    use std::io::Read;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileType, FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE,
    };
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE};
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let file_type = unsafe { GetFileType(handle) };
    if file_type == FILE_TYPE_CHAR {
        // Interactive console TTY — return immediately without blocking
        return Vec::new();
    }

    if file_type == FILE_TYPE_DISK {
        let mut buf = Vec::new();
        let stdin = std::io::stdin();
        let mut locked = stdin.lock().take(max_bytes as u64);
        let _ = locked.read_to_end(&mut buf);
        return buf;
    }

    if file_type == FILE_TYPE_PIPE {
        let deadline = Instant::now() + Duration::from_millis(max_wait_ms);
        let mut buf = Vec::new();
        let stdin = std::io::stdin();
        let mut locked = stdin.lock();
        let mut chunk = [0u8; 16_384];

        while buf.len() < max_bytes {
            let mut avail: u32 = 0;
            let peek_ok = unsafe {
                PeekNamedPipe(
                    handle,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut avail,
                    std::ptr::null_mut(),
                )
            };
            if peek_ok == 0 {
                // Pipe closed (ERROR_BROKEN_PIPE) or invalid
                break;
            }
            if avail == 0 {
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let to_read = (avail as usize).min(chunk.len()).min(max_bytes - buf.len());
            match locked.read(&mut chunk[..to_read]) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        return buf;
    }

    Vec::new()
}

// MARK: - Subcommands

fn run_mcp(args: &[String]) -> u8 {
    match parse_or_exit(args, &[], &[]) {
        ParseOrExit::Exit(code) => code,
        ParseOrExit::Parsed(_) => {
            McpServer::default().run_stdio();
            EXIT_OK
        }
    }
}

fn run_ping(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &[], &["--socket"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    send_and_print(
        "ping",
        Map::new(),
        flags.single.get("--socket").map(String::as_str),
        2000,
    )
}

fn run_status(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &[], &["--socket"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let sock = flags.single.get("--socket").map(String::as_str);
    let ping_resp = match IpcClient::send_sync(&IpcRequest::new("ping", Map::new()), sock, 2000) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Tether hub unreachable: {e}");
            return EXIT_ERROR;
        }
    };
    if !ping_resp.ok {
        eprintln!("{}", ping_resp.error.as_deref().unwrap_or("Ping failed"));
        return EXIT_ERROR;
    }
    let snap_resp =
        match IpcClient::send_sync(&IpcRequest::new("get_snapshot", Map::new()), sock, 2000) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("Tether hub unreachable: {e}");
                return EXIT_ERROR;
            }
        };
    if !snap_resp.ok {
        eprintln!(
            "{}",
            snap_resp
                .error
                .as_deref()
                .unwrap_or("Failed to get snapshot")
        );
        return EXIT_ERROR;
    }
    let out = json!({
        "daemon": ping_resp.result.unwrap_or_else(|| json!({})),
        "snapshot": snap_resp.result.unwrap_or_else(|| json!({}))
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".to_string())
    );
    EXIT_OK
}

fn run_list_todos(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &["--include-done"], &["--project", "--socket"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let mut params = Map::new();
    if let Some(project) = flags.single.get("--project") {
        params.insert("project".to_string(), Value::String(project.clone()));
    }
    if flags.flags.contains("--include-done") {
        params.insert("include_done".to_string(), Value::Bool(true));
    }
    send_and_print(
        "mcp_list_todos",
        params,
        flags.single.get("--socket").map(String::as_str),
        2000,
    )
}

fn run_create(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &[],
        &[
            "--title",
            "--project-id",
            "--description",
            "--milestones",
            "--priority",
            "--socket",
        ],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let Some(title) = flags.single.get("--title") else {
        eprintln!("Usage: tether create --title <title> [--project-id <id>] [--description <text>] [--milestones <text>] [--priority <p0|p1|p2|p3>] [--socket <path>]");
        return EXIT_USAGE;
    };
    let mut params = Map::new();
    params.insert("title".to_string(), Value::String(title.clone()));
    if let Some(pid) = flags.single.get("--project-id") {
        params.insert("project_id".to_string(), Value::String(pid.clone()));
    }
    if let Some(desc) = flags.single.get("--description") {
        params.insert("description".to_string(), Value::String(desc.clone()));
    }
    if let Some(ms) = flags.single.get("--milestones") {
        params.insert("milestones".to_string(), Value::String(ms.clone()));
    }
    if let Some(prio) = flags.single.get("--priority") {
        params.insert("priority".to_string(), Value::String(prio.clone()));
    }
    send_and_print(
        "create_todo",
        params,
        flags.single.get("--socket").map(String::as_str),
        2000,
    )
}

fn run_bind(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &[],
        &[
            "--task",
            "--session",
            "--agent",
            "--workspace",
            "--ssh-host",
            "--mode",
            "--label",
            "--project",
            "--socket",
        ],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let (Some(task), Some(session)) = (flags.single.get("--task"), flags.single.get("--session")) else {
        eprintln!("Usage: tether bind --task <id_or_title> --session <external_session_id> [--agent <codex|antigravity>]");
        return EXIT_USAGE;
    };
    let mut params = Map::new();
    params.insert("task_id_or_title".to_string(), Value::String(task.clone()));
    params.insert(
        "external_session_id".to_string(),
        Value::String(session.clone()),
    );
    params.insert(
        "agent_type".to_string(),
        Value::String(
            flags
                .single
                .get("--agent")
                .cloned()
                .unwrap_or_else(|| "codex".to_string()),
        ),
    );
    if let Some(ws) = flags.single.get("--workspace") {
        params.insert("workspace_path".to_string(), Value::String(ws.clone()));
    }
    if let Some(ssh) = flags.single.get("--ssh-host") {
        params.insert("ssh_host".to_string(), Value::String(ssh.clone()));
    }
    if let Some(mode) = flags.single.get("--mode") {
        params.insert("environment_mode".to_string(), Value::String(mode.clone()));
    }
    if let Some(label) = flags.single.get("--label") {
        params.insert("label".to_string(), Value::String(label.clone()));
    }
    if let Some(proj) = flags.single.get("--project") {
        params.insert("project_name".to_string(), Value::String(proj.clone()));
    }
    send_and_print(
        "mcp_bind_session",
        params,
        flags.single.get("--socket").map(String::as_str),
        2000,
    )
}

fn run_report_status(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &[],
        &[
            "--session",
            "--state",
            "--task",
            "--agent",
            "--hint",
            "--milestones",
            "--milestones-mode",
            "--url",
            "--workspace",
            "--ssh-host",
            "--socket",
        ],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let (Some(session), Some(state)) = (flags.single.get("--session"), flags.single.get("--state"))
    else {
        eprintln!("Usage: tether report-status --session <external_session_id> --state <running|waiting_input|blocked|turn_done|failed> [--task <task_id_or_title>] [--agent <codex|antigravity>] [--milestones <text>] [--milestones-mode <replace|append>]");
        return EXIT_USAGE;
    };
    let mut params = Map::new();
    params.insert(
        "external_session_id".to_string(),
        Value::String(session.clone()),
    );
    params.insert(
        "agent_type".to_string(),
        Value::String(
            flags
                .single
                .get("--agent")
                .cloned()
                .unwrap_or_else(|| "codex".to_string()),
        ),
    );
    params.insert("state".to_string(), Value::String(state.clone()));
    if let Some(task_id) = flags.single.get("--task") {
        params.insert("task_id".to_string(), Value::String(task_id.clone()));
    }
    if let Some(hint) = flags.single.get("--hint") {
        params.insert("hint".to_string(), Value::String(hint.clone()));
    }
    if let Some(ms) = flags.single.get("--milestones") {
        params.insert("milestones".to_string(), Value::String(ms.clone()));
    }
    if let Some(mode) = flags.single.get("--milestones-mode") {
        params.insert("milestones_mode".to_string(), Value::String(mode.clone()));
    }
    if let Some(urls) = flags.multi.get("--url").filter(|u| !u.is_empty()) {
        params.insert(
            "urls".to_string(),
            Value::Array(urls.iter().cloned().map(Value::String).collect()),
        );
    }
    if let Some(ws) = flags.single.get("--workspace") {
        params.insert("workspace_path".to_string(), Value::String(ws.clone()));
    }
    if let Some(ssh) = flags.single.get("--ssh-host") {
        params.insert("ssh_host".to_string(), Value::String(ssh.clone()));
    }
    send_and_print(
        "mcp_report_status",
        params,
        flags.single.get("--socket").map(String::as_str),
        2000,
    )
}

fn run_update_milestones(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &[],
        &["--task", "--session", "--agent", "--text", "--mode", "--socket"],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let Some(text) = flags.single.get("--text") else {
        eprintln!("Usage: tether milestones (--task <id_or_title> | --session <external_session_id> [--agent <codex|antigravity>]) --text <milestones> [--mode <replace|append>] [--socket <path>]");
        return EXIT_USAGE;
    };
    if !flags.single.contains_key("--task") && !flags.single.contains_key("--session") {
        eprintln!("Usage: tether milestones (--task <id_or_title> | --session <external_session_id> [--agent <codex|antigravity>]) --text <milestones> [--mode <replace|append>] [--socket <path>]");
        return EXIT_USAGE;
    }
    let mut params = Map::new();
    params.insert("milestones".to_string(), Value::String(text.clone()));
    if let Some(task) = flags.single.get("--task") {
        params.insert("task_id".to_string(), Value::String(task.clone()));
    }
    if let Some(session) = flags.single.get("--session") {
        params.insert(
            "external_session_id".to_string(),
            Value::String(session.clone()),
        );
    }
    if let Some(agent) = flags.single.get("--agent") {
        params.insert("agent_type".to_string(), Value::String(agent.clone()));
    }
    if let Some(mode) = flags.single.get("--mode") {
        params.insert("mode".to_string(), Value::String(mode.clone()));
    }
    send_and_print(
        "mcp_update_milestones",
        params,
        flags.single.get("--socket").map(String::as_str),
        2000,
    )
}

fn run_install_codex_hooks(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &[], &["--hooks-path", "--tether-bin"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    match CodexHooksInstaller::install_now(
        flags.single.get("--hooks-path").map(String::as_str),
        flags.single.get("--tether-bin").map(String::as_str),
    ) {
        Ok(res) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string())
            );
            EXIT_OK
        }
        Err(err) => {
            eprintln!("Failed to install Codex hooks: {err}");
            EXIT_ERROR
        }
    }
}

fn run_install_antigravity_hooks(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &[], &["--hooks-path", "--tether-bin"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    match AntigravityHooksInstaller::install_now(
        flags.single.get("--hooks-path").map(String::as_str),
        flags.single.get("--tether-bin").map(String::as_str),
    ) {
        Ok(res) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string())
            );
            EXIT_OK
        }
        Err(err) => {
            eprintln!("Failed to install Antigravity hooks: {err}");
            EXIT_ERROR
        }
    }
}

fn run_import_targets(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &["--no-create-projects"],
        &["--agent", "--project-id", "--socket"],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let mut params = Map::new();
    if let Some(agent) = flags.single.get("--agent") {
        params.insert("agent_type".to_string(), Value::String(agent.clone()));
    }
    if let Some(pid) = flags.single.get("--project-id") {
        params.insert("project_id".to_string(), Value::String(pid.clone()));
    }
    if flags.flags.contains("--no-create-projects") {
        params.insert("create_projects".to_string(), Value::Bool(false));
    }
    send_and_print(
        "import_targets",
        params,
        flags.single.get("--socket").map(String::as_str),
        10_000,
    )
}

fn run_discover_wild(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &[], &["--agent", "--socket"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let mut params = Map::new();
    if let Some(agent) = flags.single.get("--agent") {
        params.insert("agent_type".to_string(), Value::String(agent.clone()));
    }
    send_and_print(
        "discover_wild_sessions",
        params,
        flags.single.get("--socket").map(String::as_str),
        10_000,
    )
}

fn run_dispatch(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &[],
        &["--task", "--target", "--prompt", "--label", "--socket"],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let Some(task_id) = flags.single.get("--task") else {
        eprintln!("Usage: tether dispatch --task <task_id> [--target <target_id>] [--prompt <text>] [--label <label>] [--socket <path>]");
        return EXIT_USAGE;
    };
    let mut params = Map::new();
    params.insert("task_id".to_string(), Value::String(task_id.clone()));
    if let Some(tid) = flags.single.get("--target") {
        params.insert("target_id".to_string(), Value::String(tid.clone()));
    }
    if let Some(prompt) = flags.single.get("--prompt") {
        params.insert("prompt".to_string(), Value::String(prompt.clone()));
    }
    if let Some(label) = flags.single.get("--label") {
        params.insert("label".to_string(), Value::String(label.clone()));
    }
    send_and_print(
        "dispatch_session",
        params,
        flags.single.get("--socket").map(String::as_str),
        10_000,
    )
}

fn run_focus(args: &[String]) -> u8 {
    let flags = match parse_or_exit(
        args,
        &[],
        &["--session-id", "--session", "--agent", "--target", "--socket"],
    ) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let mut params = Map::new();
    if let Some(sid) = flags.single.get("--session-id") {
        params.insert("session_id".to_string(), Value::String(sid.clone()));
    }
    if let Some(ext) = flags.single.get("--session") {
        params.insert("external_session_id".to_string(), Value::String(ext.clone()));
    }
    if let Some(agent) = flags.single.get("--agent") {
        params.insert("agent_type".to_string(), Value::String(agent.clone()));
    }
    if let Some(tid) = flags.single.get("--target") {
        params.insert("target_id".to_string(), Value::String(tid.clone()));
    }
    if !params.contains_key("session_id")
        && !(params.contains_key("external_session_id") && params.contains_key("agent_type"))
    {
        eprintln!("Usage: tether focus (--session-id <id> | --session <external_id> --agent <codex|antigravity>) [--target <target_id>] [--socket <path>]");
        return EXIT_USAGE;
    }
    send_and_print(
        "focus_session",
        params,
        flags.single.get("--socket").map(String::as_str),
        5000,
    )
}

fn run_daemon(args: &[String]) -> u8 {
    let flags = match parse_or_exit(args, &[], &["--socket", "--db"]) {
        ParseOrExit::Exit(code) => return code,
        ParseOrExit::Parsed(f) => f,
    };
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to create Tokio runtime: {e}");
            return EXIT_ERROR;
        }
    };

    rt.block_on(async {
        let store = match TetherStore::open(flags.single.get("--db").map(String::as_str)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Failed to open Tether store: {e}");
                return EXIT_ERROR;
            }
        };
        let adapter_hub = Arc::new(AdapterHub::default());
        let focuser = Arc::new(WindowFocuser::new(Arc::clone(&adapter_hub)));
        let executor = Arc::new(HandoffExecutor::new(
            Arc::new(MacOsNotificationDispatcher),
            Arc::new(WorkspaceUrlOpener),
            focuser.clone(),
            Arc::new(MacOsEnvironmentMonitor),
        ));
        let hub = HubService::new(store, executor, adapter_hub, Some(focuser));
        let hub_for_ipc = Arc::clone(&hub);
        let server = IpcServer::new(
            flags.single.get("--socket").map(String::as_str),
            Arc::new(move |req| {
                let h = Arc::clone(&hub_for_ipc);
                Box::pin(async move { h.handle(req).await })
            }),
        );
        if let Err(e) = server.start() {
            eprintln!("Failed to start Tether daemon: {e}");
            return EXIT_ERROR;
        }
        hub.start_wild_session_polling(2.0);

        #[cfg(unix)]
        {
            let mut sigterm =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }

        hub.stop_wild_session_polling();
        hub.drain_pending_handoffs().await;
        server.stop();
        EXIT_OK
    })
}

fn send_and_print(
    method: &str,
    params: Map<String, Value>,
    socket_path: Option<&str>,
    timeout_ms: u64,
) -> u8 {
    match IpcClient::send_sync(&IpcRequest::new(method, params), socket_path, timeout_ms) {
        Ok(resp) => {
            if resp.ok {
                let val = resp.result.unwrap_or_else(|| json!({}));
                println!(
                    "{}",
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_string())
                );
                EXIT_OK
            } else {
                eprintln!("{}", resp.error.as_deref().unwrap_or("Command failed"));
                EXIT_ERROR
            }
        }
        Err(e) => {
            eprintln!("IPC error: {e}");
            EXIT_ERROR
        }
    }
}

// MARK: - Flag Parser

#[derive(Default)]
struct ParsedFlags {
    single: HashMap<String, String>,
    multi: HashMap<String, Vec<String>>,
    flags: HashSet<String>,
}

enum ParseOrExit {
    Parsed(ParsedFlags),
    Exit(u8),
}

fn parse_or_exit(args: &[String], bool_flags: &[&str], value_flags: &[&str]) -> ParseOrExit {
    let mut bool_set: HashSet<&str> = bool_flags.iter().copied().collect();
    bool_set.insert("--help");
    bool_set.insert("-h");
    let val_set: HashSet<&str> = value_flags.iter().copied().collect();

    let mut result = ParsedFlags::default();
    let mut idx = 0usize;
    while idx < args.len() {
        let arg = &args[idx];
        if arg.starts_with("--") {
            if let Some((name, val)) = arg.split_once('=') {
                if val_set.contains(name) {
                    result.single.insert(name.to_string(), val.to_string());
                    result
                        .multi
                        .entry(name.to_string())
                        .or_default()
                        .push(val.to_string());
                    idx += 1;
                    continue;
                } else if bool_set.contains(name) {
                    eprintln!("Flag {name} does not take a value");
                    print_usage();
                    return ParseOrExit::Exit(EXIT_USAGE);
                } else {
                    eprintln!("Unknown flag: {name}");
                    print_usage();
                    return ParseOrExit::Exit(EXIT_USAGE);
                }
            }
        }

        if bool_set.contains(arg.as_str()) {
            if arg == "--help" || arg == "-h" {
                print_usage();
                return ParseOrExit::Exit(EXIT_OK);
            }
            result.flags.insert(arg.clone());
            idx += 1;
        } else if val_set.contains(arg.as_str()) {
            if idx + 1 >= args.len() {
                eprintln!("Missing value for flag: {arg}");
                print_usage();
                return ParseOrExit::Exit(EXIT_USAGE);
            }
            let val = args[idx + 1].clone();
            result.single.insert(arg.clone(), val.clone());
            result.multi.entry(arg.clone()).or_default().push(val);
            idx += 2;
        } else if arg.starts_with('-') {
            eprintln!("Unknown flag: {arg}");
            print_usage();
            return ParseOrExit::Exit(EXIT_USAGE);
        } else {
            eprintln!("Unexpected argument: {arg}");
            print_usage();
            return ParseOrExit::Exit(EXIT_USAGE);
        }
    }
    ParseOrExit::Parsed(result)
}

fn first_non_empty(candidates: &[Option<&str>]) -> Option<String> {
    candidates
        .iter()
        .flatten()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

fn print_usage() {
    println!(
        r#"Tether CLI (tether / tether-ctl / tether-mcp)

Usage:
  tether hook --agent <codex|antigravity> [--event <name>] [--socket <path>]
  tether mcp
  tether ping [--socket <path>]
  tether status [--socket <path>]
  tether list-todos [--project <name>] [--include-done] [--socket <path>]
  tether create --title <title> [--project-id <id>] [--description <text>] [--milestones <text>] [--priority <p0|p1|p2|p3>] [--socket <path>]
  tether bind --task <id_or_title> --session <id> [--agent <codex|antigravity>] [--workspace <path>] [--ssh-host <host>] [--mode <local|client_ssh>] [--label <label>] [--project <name>] [--socket <path>]
  tether report-status --session <id> --state <running|waiting_input|blocked|turn_done|failed> [--task <id_or_title>] [--agent <codex|antigravity>] [--hint <text>] [--milestones <text>] [--milestones-mode <replace|append>] [--url <url>] [--workspace <path>] [--ssh-host <host>] [--socket <path>]
  tether milestones (--task <id_or_title> | --session <id> [--agent <codex|antigravity>]) --text <text> [--mode <replace|append>] [--socket <path>]
  tether install-codex-hooks [--hooks-path <path>] [--tether-bin <path>]
  tether import-targets [--agent <codex|antigravity>] [--project-id <id>] [--no-create-projects] [--socket <path>]
  tether discover-wild [--agent <codex|antigravity>] [--socket <path>]
  tether dispatch --task <task_id> [--target <target_id>] [--prompt <text>] [--label <label>] [--socket <path>]
  tether focus (--session-id <id> | --session <external_id> --agent <codex|antigravity>) [--target <target_id>] [--socket <path>]
  tether daemon [--socket <path>] [--db <path>]"#
    );
}
