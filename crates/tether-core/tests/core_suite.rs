use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tether_core::adapters::*;
use tether_core::domain::*;
use tether_core::handoff::*;
use tether_core::ipc::*;
use tether_core::state_machine::*;
use tether_core::storage::*;

// MARK: - 1. Domain, Validation, Timestamps & Activation Guard

#[test]
fn test_activation_guard_defaults_false_and_honors_truthy_values() {
    let empty = HashMap::new();
    assert!(!TestActivationGuard::is_suppressed_in_env(&empty));

    for val in ["0", "false", "no", "", "random"] {
        let mut m = HashMap::new();
        m.insert("TETHER_TEST_NO_ACTIVATE".to_string(), val.to_string());
        assert!(!TestActivationGuard::is_suppressed_in_env(&m));
    }
    for val in ["1", "true", "TRUE", "yes", " Yes "] {
        let mut m = HashMap::new();
        m.insert("TETHER_TEST_NO_ACTIVATE".to_string(), val.to_string());
        assert!(TestActivationGuard::is_suppressed_in_env(&m));
    }
}

#[test]
fn test_iso8601_millisecond_formatting_and_sqlite_parsing() {
    let dt = TetherTime::parse_iso8601("2026-04-15T12:34:56.789Z").unwrap();
    assert_eq!(TetherTime::format_iso8601(dt), "2026-04-15T12:34:56.789Z");

    // SQLite space-separated UTC timestamp
    let dt2 = TetherTime::parse_iso8601("2026-04-15 12:34:56").unwrap();
    assert_eq!(TetherTime::format_iso8601(dt2), "2026-04-15T12:34:56.000Z");

    // Invalid Gregorian date rejected
    assert!(TetherTime::parse_iso8601("2026-02-30T00:00:00Z").is_none());
}

#[test]
fn test_domain_validation_rules() {
    assert_eq!(
        Project::new("   ").validated().unwrap_err(),
        DomainValidationError::EmptyProjectName
    );
    assert_eq!(
        TodoTask::new("  ").validated().unwrap_err(),
        DomainValidationError::EmptyTaskTitle
    );

    let mut ssh_target = WorkspaceTarget::new("p1", "Remote", AgentType::Antigravity, EnvironmentMode::ClientSsh);
    ssh_target.workspace_path = "/root/repo".to_string();
    assert_eq!(
        ssh_target.validated().unwrap_err(),
        DomainValidationError::MissingSshHost
    );

    let mut global_rule = HandoffRule::new(
        HandoffScope::Global,
        Some("bad-scope".to_string()),
        HandoffTrigger::OnTurnDone,
    );
    assert_eq!(
        global_rule.validated().unwrap_err(),
        DomainValidationError::InvalidGlobalScopeId
    );
    global_rule.scope = HandoffScope::Project;
    global_rule.scope_id = None;
    assert_eq!(
        global_rule.validated().unwrap_err(),
        DomainValidationError::MissingScopeId
    );
}

// MARK: - 2. Dual-Track URL Extractor

#[test]
fn test_url_extractor_markdown_cjk_balanced_parens_and_truncation() {
    let text = r#"
        Created [PR](https://github.com/org/repo/pull/123).
        中文链接：https://docs.example.com/docx/Abc123?from=wiki#heading，请查看！
        Reference: [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)).
        Adjacent: [https://a.example.com/one](https://b.example.com/two),https://c.example.com/three
        Preview: `http://localhost:3000/preview`!
        Intranet: http://ci-box:8080/job/42
        Noise: /Users/dev/file.rs file:///tmp/a codex://threads/1 ftp://bad.com http://bareword
        Truncated: (https://example.com/sub/...). https://example.com/path/…
    "#;
    let urls = UrlExtractor::extract_urls(text);
    assert_eq!(
        urls,
        vec![
            "https://github.com/org/repo/pull/123",
            "https://docs.example.com/docx/Abc123?from=wiki#heading",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            "https://a.example.com/one",
            "https://b.example.com/two",
            "https://c.example.com/three",
            "http://localhost:3000/preview",
            "http://ci-box:8080/job/42",
        ]
    );

    // Explicit validation preserves host casing while lowercasing scheme & deduplicating
    let explicit = UrlExtractor::validate_explicit_urls(&[
        "  HTTPS://GitHub.com/org/repo/pull/1 ".to_string(),
        "https://github.com/org/repo/pull/1".to_string(),
        "https://example.com/sub/...".to_string(),
        "http://127.0.0.1:8000/health".to_string(),
    ]);
    assert_eq!(
        explicit,
        vec![
            "https://GitHub.com/org/repo/pull/1",
            "http://127.0.0.1:8000/health",
        ]
    );
}

// MARK: - 3. SQLite Persistence, WAL, Migrations & CRUD

#[test]
fn test_sqlite_schema_wal_crud_and_default_rules() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("tether.sqlite");
    let store = TetherStore::open(Some(db_path.to_str().unwrap())).unwrap();

    // Verify WAL mode and foreign_keys enabled
    let (journal_mode, fk): (String, i64) = store
        .database
        .with_conn(|conn| {
            let jm: String = conn.query_row("PRAGMA journal_mode;", [], |r| r.get(0))?;
            let fk: i64 = conn.query_row("PRAGMA foreign_keys;", [], |r| r.get(0))?;
            Ok((jm, fk))
        })
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    assert_eq!(fk, 1);

    // Default global rules seeded once
    store.seed_default_global_rules_if_empty(TetherTime::now()).unwrap();
    let global_rules = store.list_rules(Some(HandoffScope::Global), None).unwrap();
    assert_eq!(global_rules.len(), 4);

    // Project + Target + Task + Session CRUD
    let proj = store.create_project(&Project::new("Tether")).unwrap();
    let mut target = WorkspaceTarget::new(&proj.id, "Local AGY", AgentType::Antigravity, EnvironmentMode::Local);
    target.workspace_path = "/tmp/repo".to_string();
    let target = store.create_target(&target).unwrap();

    let mut task = TodoTask::new("Refactor to Rust");
    task.project_id = Some(proj.id.clone());
    task.tags = vec!["rust".to_string(), "rust".to_string(), "  tauri ".to_string()];
    let task = store.create_task(&task).unwrap();
    assert_eq!(task.tags, vec!["rust", "tauri"]);

    let mut sess = AgentSession::new(AgentType::Antigravity, "conv-1");
    sess.task_id = Some(task.id.clone());
    sess.target_id = Some(target.id.clone());
    sess.state = SessionState::Running;
    let res = store
        .upsert_session_with_recompute(&sess, true, TetherTime::now())
        .unwrap();
    assert_eq!(res.target_task.unwrap().status, TaskStatus::InProgress);

    // Reopen database from disk to verify durability
    drop(store);
    let reopened = TetherStore::open(Some(db_path.to_str().unwrap())).unwrap();
    assert_eq!(reopened.list_projects(true).unwrap().len(), 1);
    assert_eq!(reopened.get_task(&task.id).unwrap().unwrap().status, TaskStatus::InProgress);
}

// MARK: - 4. Two-Layer State Machine & Human-Only Done

#[test]
fn test_two_layer_state_machine_and_human_only_done() {
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let task = store.create_task(&TodoTask::new("Build core")).unwrap();

    // Agent cannot mark done
    assert_eq!(
        SessionStateMachine::validate_agent_reported_session_state("done").unwrap_err(),
        StateMachineError::HumanOnlyDoneRequired
    );
    assert!(matches!(
        store.mark_task_done(&task.id, ActionActor::Agent, TetherTime::now()),
        Err(StorageError::StateMachine(StateMachineError::HumanOnlyDoneRequired))
    ));

    // Session 1 running -> in_progress
    let mut e1 = SessionStateEvent::new(AgentType::Codex, "s1", SessionState::Running);
    e1.event_seq = Some(1);
    let r1 = store.apply_session_event(&e1, Some(&task.id), "hook").unwrap();
    assert_eq!(r1.updated_task.as_ref().unwrap().status, TaskStatus::InProgress);

    // Session 2 waiting_input -> attention (overrides running)
    let mut e2 = SessionStateEvent::new(AgentType::Antigravity, "s2", SessionState::WaitingInput);
    e2.event_seq = Some(1);
    let r2 = store.apply_session_event(&e2, Some(&task.id), "mcp").unwrap();
    assert_eq!(r2.updated_task.as_ref().unwrap().status, TaskStatus::Attention);
    assert_eq!(r2.fired_triggers, vec![HandoffTrigger::OnWaitingInput]);

    // Ignoring session 2 drops task back to in_progress
    let (_, after_ignore, _) = store
        .set_session_ignored(&r2.session.id, true, TetherTime::now())
        .unwrap();
    assert_eq!(after_ignore.unwrap().status, TaskStatus::InProgress);

    // Stale event (seq 0 < seq 1) is ignored
    let mut stale = SessionStateEvent::new(AgentType::Codex, "s1", SessionState::Failed);
    stale.event_seq = Some(0);
    let r_stale = store.apply_session_event(&stale, None, "hook").unwrap();
    assert_eq!(r_stale.outcome, SessionTransitionOutcome::StaleIgnored);

    // Session 1 turn_done with URL in output -> in_review + OnTurnDone + OnAllSessionsDone
    let mut e3 = SessionStateEvent::new(AgentType::Codex, "s1", SessionState::TurnDone);
    e3.event_seq = Some(2);
    e3.turn_done_output_text = Some("Opened PR https://github.com/tether/app/pull/42!".to_string());
    let r3 = store.apply_session_event(&e3, None, "hook").unwrap();
    assert_eq!(r3.updated_task.as_ref().unwrap().status, TaskStatus::InReview);
    assert_eq!(
        r3.session.extracted_urls,
        vec!["https://github.com/tether/app/pull/42"]
    );
    assert!(r3.fired_triggers.contains(&HandoffTrigger::OnTurnDone));
    assert!(r3.fired_triggers.contains(&HandoffTrigger::OnAllSessionsDone));

    // Only human can mark done; terminal done stays sticky against passive session events
    let done_task = store
        .mark_task_done(&task.id, ActionActor::Human, TetherTime::now())
        .unwrap();
    assert_eq!(done_task.status, TaskStatus::Done);
    let mut e4 = SessionStateEvent::new(AgentType::Codex, "s1", SessionState::Failed);
    e4.event_seq = Some(3);
    let r4 = store.apply_session_event(&e4, None, "hook").unwrap();
    assert_eq!(r4.updated_task.as_ref().unwrap().status, TaskStatus::Done);
    assert!(r4.fired_triggers.is_empty());
}

// MARK: - 5. 3-Layer Handoff Resolution & Executor

#[tokio::test]
async fn test_three_layer_handoff_rules_and_executor() {
    let mut proj = Project::new("Core");
    proj.post_actions = PostActions::new(vec!["https://ci.example.com/proj".to_string()], true);
    let mut task = TodoTask::new("Ship release");
    task.project_id = Some(proj.id.clone());
    task.post_actions = PostActions::new(vec!["https://pr.example.com/1".to_string()], false);
    let mut sess = AgentSession::new(AgentType::Codex, "cx-1");
    sess.task_id = Some(task.id.clone());
    sess.extracted_urls = vec!["https://preview.example.com/1".to_string()];

    let mut rules = HandoffRule::default_global_rules(TetherTime::now());

    // Project rule overrides global on_all_sessions_done to auto_open extracted URLs + focus
    let mut proj_rule = HandoffRule::new(
        HandoffScope::Project,
        Some(proj.id.clone()),
        HandoffTrigger::OnAllSessionsDone,
    );
    proj_rule.actions = vec![
        HandoffAction::Notify {
            mode: NotifyMode::Persistent,
            sound: true,
        },
        HandoffAction::FocusSession,
        HandoffAction::OpenUrl,
        HandoffAction::OpenExtractedUrl {
            trigger_mode: UrlTriggerMode::AutoOpen,
        },
    ];
    rules.push(proj_rule);

    let ctx = HandoffContext {
        project: Some(proj.clone()),
        task: Some(task.clone()),
        session: Some(sess.clone()),
        sibling_sessions: vec![sess.clone()],
        environment: HandoffEnvironment::default(),
    };

    let notif = Arc::new(InMemoryNotificationDispatcher::new(true));
    let opener = Arc::new(RecordingUrlOpener::new(true));
    let focuser = Arc::new(RecordingSessionFocuser::new(true));
    let exec = HandoffExecutor::new(
        notif.clone(),
        opener.clone(),
        focuser.clone(),
        Arc::new(FixedEnvironmentMonitor::default()),
    );

    let res = exec
        .execute(
            &[HandoffTrigger::OnAllSessionsDone],
            ctx.clone(),
            None,
            &rules,
            Some("evt-1"),
        )
        .await;

    // Project post_actions.auto_open == true -> ci.example.com opens; task auto_open == false -> stays click-to-open;
    // extracted auto_open -> preview.example.com opens
    assert_eq!(
        res.opened_urls,
        vec!["https://ci.example.com/proj", "https://preview.example.com/1"]
    );
    assert_eq!(res.focused_session_id, Some(sess.id.clone()));
    assert_eq!(notif.take_dispatched().len(), 1);

    // Narrower disabled task rule suppresses inherited project/global rules
    let mut disabled_task_rule = HandoffRule::new(
        HandoffScope::Task,
        Some(task.id.clone()),
        HandoffTrigger::OnAllSessionsDone,
    );
    disabled_task_rule.enabled = false;
    rules.push(disabled_task_rule);

    let plan = HandoffResolver::resolve(HandoffTrigger::OnAllSessionsDone, &ctx, &rules);
    assert!(plan.is_suppressed_by_rule_disabled);
    assert!(plan.effective_actions.is_empty());
    assert!(plan.auto_open_urls.is_empty());

    // Banner mode must dispatch (only Silent suppresses OS notifications)
    let mut banner_rule = HandoffRule::new(HandoffScope::Global, None, HandoffTrigger::OnTurnDone);
    banner_rule.actions = vec![HandoffAction::Notify {
        mode: NotifyMode::Banner,
        sound: false,
    }];
    banner_rule.conditions = HandoffConditions::new(false, false);
    let notif_banner = Arc::new(InMemoryNotificationDispatcher::new(true));
    let exec_banner = HandoffExecutor::new(
        notif_banner.clone(),
        Arc::new(RecordingUrlOpener::new(true)),
        Arc::new(RecordingSessionFocuser::new(true)),
        Arc::new(FixedEnvironmentMonitor::default()),
    );
    let res_banner = exec_banner
        .execute(
            &[HandoffTrigger::OnTurnDone],
            ctx.clone(),
            None,
            &[banner_rule],
            Some("evt-banner"),
        )
        .await;
    assert!(res_banner.dispatched_notification.is_some());
    assert_eq!(
        res_banner.dispatched_notification.unwrap().mode,
        NotifyMode::Banner
    );
    assert_eq!(notif_banner.take_dispatched().len(), 1);

    // Silent mode must NOT dispatch
    let mut silent_rule = HandoffRule::new(HandoffScope::Global, None, HandoffTrigger::OnTurnDone);
    silent_rule.actions = vec![HandoffAction::Notify {
        mode: NotifyMode::Silent,
        sound: false,
    }];
    let notif_silent = Arc::new(InMemoryNotificationDispatcher::new(true));
    let exec_silent = HandoffExecutor::new(
        notif_silent.clone(),
        Arc::new(RecordingUrlOpener::new(true)),
        Arc::new(RecordingSessionFocuser::new(true)),
        Arc::new(FixedEnvironmentMonitor::default()),
    );
    let res_silent = exec_silent
        .execute(
            &[HandoffTrigger::OnTurnDone],
            ctx,
            None,
            &[silent_rule],
            Some("evt-silent"),
        )
        .await;
    assert!(res_silent.dispatched_notification.is_none());
    assert!(notif_silent.take_dispatched().is_empty());
}

// MARK: - 6. Antigravity conversationId & 501 -> AX Link Jump-Back

struct MockHttp {
    responses: HashMap<String, (u16, serde_json::Value)>,
}

#[async_trait::async_trait]
impl HttpTransport for MockHttp {
    async fn post_json(
        &self,
        url: &str,
        _headers: &[(String, String)],
        _body: &[u8],
    ) -> Result<HttpResponseData, String> {
        let method = url.rsplit('/').next().unwrap_or("");
        if let Some((status, val)) = self.responses.get(method) {
            Ok(HttpResponseData {
                status: *status,
                body: serde_json::to_vec(val).unwrap(),
            })
        } else {
            Err("connection refused".to_string())
        }
    }
}

struct MockWindowCtrl {
    ax_calls: Mutex<Vec<Vec<String>>>,
    ax_result: bool,
}

#[async_trait::async_trait]
impl AppWindowControlling for MockWindowCtrl {
    async fn activate_application(&self, _bid: Option<&str>, _hints: &[String]) -> bool {
        true
    }
    async fn raise_window(&self, _bid: Option<&str>, _hints: &[String], _titles: &[String]) -> bool {
        true
    }
    async fn focus_conversation_link(
        &self,
        _bid: Option<&str>,
        _hints: &[String],
        url_path_suffixes: &[String],
        _titles: &[String],
    ) -> bool {
        self.ax_calls.lock().unwrap().push(url_path_suffixes.to_vec());
        self.ax_result
    }
}

#[tokio::test]
async fn test_antigravity_canonical_conversation_id_and_501_ax_fallback() {
    let dir = TempDir::new().unwrap();
    let daemon_dir = dir.path().join("daemon");
    fs::create_dir_all(&daemon_dir).unwrap();
    fs::write(
        daemon_dir.join("hub_54623.json"),
        r#"{"pid":99999,"httpPort":54623,"csrfToken":"secret"}"#,
    )
    .unwrap();

    let mut responses = HashMap::new();
    responses.insert(
        "GetAllCascadeTrajectories".to_string(),
        (
            200,
            serde_json::json!({
                "trajectorySummaries": {
                    "conv-canonical-123": {
                        "trajectoryId": "traj-internal-999",
                        "title": "Fix Rust FFI",
                        "status": "CASCADE_RUN_STATUS_RUNNING"
                    }
                }
            }),
        ),
    );
    responses.insert(
        "SmartFocusConversation".to_string(),
        (501, serde_json::json!({ "code": "unimplemented" })),
    );

    let win_ctrl = Arc::new(MockWindowCtrl {
        ax_calls: Mutex::new(Vec::new()),
        ax_result: true,
    });

    let mut cfg = AntigravityConfig::from_env(HashMap::new());
    cfg.daemon_directory = daemon_dir;
    cfg.summaries_database_path = dir.path().join("missing.db").to_string_lossy().to_string();
    cfg.app_support_directory = dir.path().join("empty_app_support");
    cfg.pid_is_alive = Arc::new(|pid| pid == 99999);
    cfg.http_transport = Arc::new(MockHttp { responses });
    cfg.window_controller = win_ctrl.clone();
    cfg.url_opener = Arc::new(RecordingUrlOpener::new(false));

    let adapter = AntigravityAdapter::new(cfg);

    // 1. discoverWildSessions MUST use canonical conversationId map key, NOT trajectoryId
    let (sessions, _) = adapter.discover_wild_sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "conv-canonical-123");

    // 2. focusSession with legacy trajectoryId resolves to conv-canonical-123 on 501 and invokes AXLink `/c/conv-canonical-123`
    let legacy_session = AgentSession::new(AgentType::Antigravity, "traj-internal-999");
    assert!(adapter.focus_session(&legacy_session, None).await);

    let calls = win_ctrl.ax_calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0][0], "/c/conv-canonical-123");
    assert_eq!(calls[0][1], "/c/traj-internal-999");
}

// MARK: - 7. Codex Hooks Backup-and-Merge Installer

#[test]
fn test_codex_hooks_installer_backup_merge_and_idempotency() {
    let dir = TempDir::new().unwrap();
    let hooks_path = dir.path().join("hooks.json");
    let original = r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          { "type": "command", "command": "/usr/local/bin/my-custom-hook --flag", "timeout": 5 }
        ]
      }
    ]
  }
}
"#;
    fs::write(&hooks_path, original).unwrap();

    let res = CodexHooksInstaller::install(
        Some(hooks_path.to_str().unwrap()),
        Some("/opt/Tether.app/Contents/Helpers/tether"),
        TetherTime::now(),
    )
    .unwrap();
    assert!(res.changed);
    assert_eq!(res.events_updated.len(), 5);
    let backup_path = res.backup_path.expect("backup must be created");
    assert_eq!(fs::read_to_string(&backup_path).unwrap(), original);

    // Verify 0600 permissions on Unix
    #[cfg(unix)]
    {
        let mode = fs::metadata(&hooks_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Verify existing non-Tether hook preserved AND status fully installed
    let updated: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    let stop_groups = updated["hooks"]["Stop"].as_array().unwrap();
    assert_eq!(stop_groups.len(), 2);
    assert_eq!(
        stop_groups[0]["hooks"][0]["command"],
        "/usr/local/bin/my-custom-hook --flag"
    );

    let status = CodexHooksInstaller::inspect_status(
        Some(hooks_path.to_str().unwrap()),
        Some("/opt/Tether.app/Contents/Helpers/tether"),
    );
    assert!(status.is_fully_installed);
    assert!(status.missing_events.is_empty());

    // Idempotent second install makes no changes and creates no second backup
    let res2 = CodexHooksInstaller::install(
        Some(hooks_path.to_str().unwrap()),
        Some("/opt/Tether.app/Contents/Helpers/tether"),
        TetherTime::now(),
    )
    .unwrap();
    assert!(!res2.changed);
    assert!(res2.backup_path.is_none());
}

// MARK: - 8. UDS IPC Lifecycle, 0600 Permissions & Concurrency

#[tokio::test]
async fn test_uds_ipc_lifecycle_permissions_and_concurrency() {
    let sock_path = format!("/tmp/tether_rs_test_{}_{}.sock", std::process::id(), &new_uuid()[..6]);
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let hub = HubService::with_defaults(store);
    let hub_clone = Arc::clone(&hub);

    let server = IpcServer::new(
        Some(&sock_path),
        Arc::new(move |req| {
            let h = Arc::clone(&hub_clone);
            Box::pin(async move { h.handle(req).await })
        }),
    );
    server.start().unwrap();

    // Check 0600 socket permissions on Unix
    #[cfg(unix)]
    {
        let mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Second server on same live socket rejected
    let server2 = IpcServer::new(
        Some(&sock_path),
        Arc::new(|req| Box::pin(async move { IpcResponse::success(req.id, serde_json::json!({})) })),
    );
    assert!(matches!(server2.start(), Err(IpcError::DaemonAlreadyRunning(_))));

    // Concurrent client calls
    let mut handles = Vec::new();
    for i in 0..16 {
        let sp = sock_path.clone();
        handles.push(tokio::spawn(async move {
            let mut params = serde_json::Map::new();
            params.insert("title".to_string(), serde_json::json!(format!("Task {i}")));
            let resp = IpcClient::send(IpcRequest::new("create_todo", params), Some(sp), 2000)
                .await
                .unwrap();
            assert!(resp.ok);
        }));
    }
    for h in handles {
        h.await.unwrap();
    }

    let snap = IpcClient::send(
        IpcRequest::new("get_snapshot", serde_json::Map::new()),
        Some(sock_path.clone()),
        2000,
    )
    .await
    .unwrap();
    assert!(snap.ok);
    assert_eq!(snap.result.unwrap()["tasks"].as_array().unwrap().len(), 16);

    server.stop();
    assert!(!std::path::Path::new(&sock_path).exists());
}

// MARK: - 9. MCP Server Dual-Framing & Human-Only Done Guard

struct FakeMcpTransport {
    hub: Arc<HubService>,
}

impl McpTransportClient for FakeMcpTransport {
    fn send(&self, request: &IpcRequest) -> Result<IpcResponse, IpcError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        Ok(rt.block_on(self.hub.handle(request.clone())))
    }
}

#[test]
fn test_mcp_server_content_length_and_newline_framing() {
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let task = store.create_task(&TodoTask::new("MCP Test Task")).unwrap();
    let hub = HubService::with_defaults(store);
    let mcp = McpServer::new(Arc::new(FakeMcpTransport { hub }));

    // Build combined stream: Content-Length initialize + notification (silent) + newline tool call rejecting "done" + Content-Length list_todos
    let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#;
    let notif_body = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let reject_done_body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"tether_report_status","arguments":{"external_session_id":"s1","agent_type":"codex","state":"done"}}}"#;
    let list_body = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"tether_list_todos","arguments":{}}}"#;

    let mut input = Vec::new();
    input.extend_from_slice(format!("Content-Length: {}\r\n\r\n{}", init_body.len(), init_body).as_bytes());
    input.extend_from_slice(format!("{notif_body}\n").as_bytes());
    input.extend_from_slice(format!("{reject_done_body}\n").as_bytes());
    input.extend_from_slice(format!("Content-Length: {}\r\n\r\n{}", list_body.len(), list_body).as_bytes());

    let mut output = Vec::new();
    mcp.run_streams(&mut &input[..], &mut output);

    // Parse framed responses
    let mut out_buf = output;
    let f1 = mcp.extract_next_frame(&mut out_buf, true).unwrap();
    assert_eq!(f1.framing, McpFraming::ContentLength);
    let v1: serde_json::Value = serde_json::from_slice(&f1.payload).unwrap();
    assert_eq!(v1["id"], 1);
    assert_eq!(v1["result"]["serverInfo"]["name"], "tether-mcp");

    let f2 = mcp.extract_next_frame(&mut out_buf, true).unwrap();
    assert_eq!(f2.framing, McpFraming::Newline);
    let v2: serde_json::Value = serde_json::from_slice(&f2.payload).unwrap();
    assert_eq!(v2["id"], 2);
    assert_eq!(v2["result"]["isError"], true);
    assert!(v2["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("human-only"));

    let f3 = mcp.extract_next_frame(&mut out_buf, true).unwrap();
    assert_eq!(f3.framing, McpFraming::ContentLength);
    let v3: serde_json::Value = serde_json::from_slice(&f3.payload).unwrap();
    assert_eq!(v3["id"], 3);
    assert_eq!(v3["result"]["isError"], false);
    assert!(v3["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains(&task.title));

    // Notification emitted nothing extra
    assert!(mcp.extract_next_frame(&mut out_buf, true).is_none());
}

// MARK: - 10. Codex Adapter Discovery & SSH Deep-Link Focus

#[tokio::test]
async fn test_codex_adapter_discovery_and_ssh_focus() {
    let dir = TempDir::new().unwrap();
    let codex_home = dir.path().join(".codex");
    fs::create_dir_all(&codex_home).unwrap();

    fs::write(
        codex_home.join(".codex-global-state.json"),
        r#"{
            "codex-managed-remote-connections": [
                { "hostId": "remote-ssh-discovered:dev-gpu", "alias": "dev-gpu" }
            ],
            "local-projects": {
                "p-local": { "id": "p-local", "name": "LocalRepo", "rootPaths": ["/tmp/local-repo"] }
            },
            "remote-projects": [
                { "id": "p-remote", "hostId": "remote-ssh-discovered:dev-gpu", "remotePath": "/root/work", "label": "GPU Work" }
            ],
            "thread-project-membership-host-ids": {
                "th-ssh-1": "remote-ssh-discovered:dev-gpu"
            }
        }"#,
    )
    .unwrap();

    fs::write(
        codex_home.join("session_index.jsonl"),
        "{\"id\":\"th-ssh-1\",\"thread_name\":\"Tune kernel\",\"updated_at\":\"2026-04-15T10:00:00.000Z\"}\n{bad json line}\n",
    )
    .unwrap();

    let opener = Arc::new(RecordingUrlOpener::new(true));
    let mut cfg = CodexConfig::from_env(HashMap::new());
    cfg.codex_home_directory = codex_home;
    cfg.url_opener = opener.clone();
    cfg.window_controller = Arc::new(MockWindowCtrl {
        ax_calls: Mutex::new(Vec::new()),
        ax_result: true,
    });
    let adapter = CodexAdapter::new(cfg);

    let (targets, _) = adapter.discover_targets().await;
    assert_eq!(targets.len(), 2);
    assert!(targets
        .iter()
        .any(|t| t.environment_mode == EnvironmentMode::ClientSsh && t.ssh_host.as_deref() == Some("dev-gpu")));

    let (wilds, warnings) = adapter.discover_wild_sessions().await;
    assert_eq!(wilds.len(), 1);
    assert_eq!(wilds[0].external_session_id, "th-ssh-1");
    assert_eq!(wilds[0].environment_mode, EnvironmentMode::ClientSsh);
    assert_eq!(wilds[0].ssh_host.as_deref(), Some("dev-gpu"));
    assert_eq!(warnings.len(), 1); // 1 malformed line warning

    // Focus SSH thread opens codex://threads/th-ssh-1?hostId=remote-ssh-discovered%3Adev-gpu
    let sess = wilds[0].to_agent_session();
    assert!(adapter.focus_session(&sess, None).await);
    let opened = opener.recorded();
    assert_eq!(opened.len(), 1);
    assert!(opened[0].starts_with("codex://threads/th-ssh-1?hostId="));
}

// MARK: - 11. Apple Reminders Bidirectional Project Sync

#[test]
fn test_reminders_bidirectional_sync_project_scoping_and_idempotency() {
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let hub = HubService::with_defaults(store.clone());

    let proj_synced = hub
        .create_project(None, "Alpha".to_string(), "#5b7fa6".to_string(), None, true, PostActions::default())
        .unwrap();
    let proj_unmapped = hub
        .create_project(None, "Beta".to_string(), "#94a3b8".to_string(), None, false, PostActions::default())
        .unwrap();

    let task_alpha = hub
        .create_task(
            None,
            Some(proj_synced.id.clone()),
            "Ship v2 release".to_string(),
            "Run full checklist".to_string(),
            TaskPriority::P1,
            Vec::new(),
            None,
            Vec::new(),
            PostActions::default(),
        )
        .unwrap();

    // Task in unmapped project should NEVER be pushed to Reminders
    let _task_beta = hub
        .create_task(
            None,
            Some(proj_unmapped.id.clone()),
            "Private beta task".to_string(),
            String::new(),
            TaskPriority::P2,
            Vec::new(),
            None,
            Vec::new(),
            PostActions::default(),
        )
        .unwrap();

    let backend = Arc::new(MockRemindersBackend::authorized(
        vec![ReminderListInfo {
            id: "list-alpha".to_string(),
            title: "Alpha Reminders".to_string(),
            color: "#5b7fa6".to_string(),
        }],
        vec![
            ReminderItem {
                id: "rem-incoming-1".to_string(),
                local_id: None,
                list_id: "list-alpha".to_string(),
                title: "Buy test device".to_string(),
                notes: "From iPhone".to_string(),
                completed: false,
                priority: 1,
                due_at: None,
                modified_at: Some(TetherTime::format_iso8601(TetherTime::now())),
            },
            // Historical already-completed reminder should not flood Tether on initial pull
            ReminderItem {
                id: "rem-old-done".to_string(),
                local_id: None,
                list_id: "list-alpha".to_string(),
                title: "Old finished reminder".to_string(),
                notes: String::new(),
                completed: true,
                priority: 0,
                due_at: None,
                modified_at: None,
            },
        ],
    ));

    let sync_svc = RemindersSyncService::new(backend.clone());
    store
        .upsert_reminders_mapping(&RemindersProjectMapping {
            project_id: proj_synced.id.clone(),
            reminder_list_id: "list-alpha".to_string(),
            reminder_list_name: "Alpha Reminders".to_string(),
            enabled: true,
            last_synced_at: None,
        })
        .unwrap();

    // 1. Initial sync: pushes task_alpha -> Reminders, pulls rem-incoming-1 -> Tether
    let r1 = sync_svc.sync_all(&hub);
    assert!(r1.errors.is_empty());
    assert_eq!(r1.synced_projects, 1);
    assert_eq!(r1.pushed_to_reminders, 1);
    assert_eq!(r1.pulled_from_reminders, 1);

    let rems_after_1 = backend.fetch_reminders("list-alpha").unwrap();
    assert!(rems_after_1.iter().any(|r| r.title == "Ship v2 release" && !r.completed));
    assert!(!rems_after_1.iter().any(|r| r.title == "Private beta task"));

    let alpha_tasks = store
        .list_tasks(Some(&proj_synced.id), false, None, true)
        .unwrap();
    let pulled_task = alpha_tasks
        .iter()
        .find(|t| t.title == "Buy test device")
        .expect("pulled task must exist in Alpha project");
    assert_eq!(pulled_task.priority, TaskPriority::P0);
    assert!(pulled_task.tags.is_empty());
    assert!(!alpha_tasks.iter().any(|t| t.title == "Old finished reminder"));

    // 2. Idempotent re-sync: 0 changes, no ping-pong loop
    let r2 = sync_svc.sync_all(&hub);
    assert!(!r2.has_changes());

    // 3. Tether Done -> syncs completed=true to Apple Reminders
    hub.mark_task_done(&task_alpha.id, ActionActor::Human).unwrap();
    let r3 = sync_svc.sync_all(&hub);
    assert_eq!(r3.status_synced_to_reminders, 1);
    assert_eq!(r3.status_synced_from_reminders, 0);
    let rems_after_3 = backend.fetch_reminders("list-alpha").unwrap();
    let synced_alpha_rem = rems_after_3
        .iter()
        .find(|r| r.title == "Ship v2 release")
        .unwrap();
    assert!(synced_alpha_rem.completed);

    // 4. Apple Reminders external completion -> marks Tether task Done
    {
        let mut guard = backend.reminders.lock().unwrap();
        let incoming = guard.iter_mut().find(|r| r.id == "rem-incoming-1").unwrap();
        incoming.completed = true;
    }
    let r4 = sync_svc.sync_all(&hub);
    assert_eq!(r4.status_synced_from_reminders, 1);
    assert_eq!(
        store.get_task(&pulled_task.id).unwrap().unwrap().status,
        TaskStatus::Done
    );

    // 5. Apple Reminders external uncheck -> reopens Tether task
    {
        let mut guard = backend.reminders.lock().unwrap();
        let incoming = guard.iter_mut().find(|r| r.id == "rem-incoming-1").unwrap();
        incoming.completed = false;
    }
    let r5 = sync_svc.sync_all(&hub);
    assert_eq!(r5.status_synced_from_reminders, 1);
    assert_eq!(
        store.get_task(&pulled_task.id).unwrap().unwrap().status,
        TaskStatus::Backlog
    );

    // 6. Tether Reopen -> unchecks reminder in Apple Reminders
    hub.reopen_task(&task_alpha.id, ActionActor::Human).unwrap();
    let r6 = sync_svc.sync_all(&hub);
    assert_eq!(r6.status_synced_to_reminders, 1);
    let rems_after_6 = backend.fetch_reminders("list-alpha").unwrap();
    assert!(!rems_after_6
        .iter()
        .find(|r| r.title == "Ship v2 release")
        .unwrap()
        .completed);

    // 7. Strict 1:1 enforcement: another project CANNOT bind to an already-linked Reminder list
    let dup_err = store.upsert_reminders_mapping(&RemindersProjectMapping {
        project_id: proj_unmapped.id.clone(),
        reminder_list_id: "list-alpha".to_string(),
        reminder_list_name: "Alpha Reminders".to_string(),
        enabled: true,
        last_synced_at: None,
    });
    assert!(matches!(dup_err, Err(StorageError::ReminderListAlreadyBound { .. })));

    // Same project updating its own mapping (toggle enabled) still succeeds
    store
        .upsert_reminders_mapping(&RemindersProjectMapping {
            project_id: proj_synced.id.clone(),
            reminder_list_id: "list-alpha".to_string(),
            reminder_list_name: "Alpha Reminders".to_string(),
            enabled: false,
            last_synced_at: None,
        })
        .unwrap();

    // 8. Create list and map + cascade delete on project removal
    let created_map = sync_svc
        .create_list_and_map(&store, &proj_unmapped.id, "Beta Synced")
        .unwrap();
    assert_eq!(created_map.reminder_list_name, "Beta Synced");
    assert_eq!(store.list_reminders_mappings().unwrap().len(), 2);

    hub.delete_project(&proj_unmapped.id).unwrap();
    let remaining_maps = store.list_reminders_mappings().unwrap();
    assert_eq!(remaining_maps.len(), 1);
    assert_eq!(remaining_maps[0].project_id, proj_synced.id);

    // After unlinking proj_synced, list-alpha can be bound by a newly created project
    store.delete_reminders_mapping(&proj_synced.id).unwrap();
    let proj_gamma = hub
        .create_project(None, "Gamma".to_string(), "#4d8b6f".to_string(), None, false, PostActions::default())
        .unwrap();
    store
        .upsert_reminders_mapping(&RemindersProjectMapping {
            project_id: proj_gamma.id.clone(),
            reminder_list_id: "list-alpha".to_string(),
            reminder_list_name: "Alpha Reminders".to_string(),
            enabled: true,
            last_synced_at: None,
        })
        .unwrap();
}

// MARK: - 12. Antigravity Hooks Installer Backup, Non-Destructive Merge & Idempotency

#[test]
fn test_antigravity_hooks_installer_backup_merge_and_idempotency() {
    let dir = TempDir::new().unwrap();
    let hooks_path = dir.path().join("hooks.json");
    let path_str = hooks_path.to_string_lossy().to_string();

    // Seed with an existing user hook that MUST be preserved intact
    fs::write(
        &hooks_path,
        r#"{
  "lint-checker": {
    "PostToolUse": [
      {
        "matcher": "run_command",
        "hooks": [{ "type": "command", "command": "./scripts/lint.sh" }]
      }
    ]
  }
}"#,
    )
    .unwrap();

    let status_before = AntigravityHooksInstaller::inspect_status_with_env(
        Some(&path_str),
        Some("/Applications/Tether.app/Contents/Helpers/tether"),
        &HashMap::new(),
    );
    assert!(!status_before.is_fully_installed);
    assert_eq!(status_before.missing_events.len(), 3);

    let res1 = AntigravityHooksInstaller::install_with_env(
        Some(&path_str),
        Some("/Applications/Tether.app/Contents/Helpers/tether"),
        &HashMap::new(),
        TetherTime::now(),
    )
    .unwrap();
    assert!(res1.changed);
    assert!(res1.backup_path.is_some());
    assert!(std::path::Path::new(res1.backup_path.as_ref().unwrap()).exists());

    // Verify existing hook preserved & tether-sync installed with flat arrays
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    assert!(written.get("lint-checker").is_some());
    let tether_sync = written.get("tether-sync").expect("tether-sync present");
    assert_eq!(tether_sync["enabled"], true);
    assert!(tether_sync["SessionStart"].is_array());
    assert!(tether_sync["PreInvocation"].is_array());
    assert!(tether_sync["Stop"].is_array());

    let status_after = AntigravityHooksInstaller::inspect_status_with_env(
        Some(&path_str),
        Some("/Applications/Tether.app/Contents/Helpers/tether"),
        &HashMap::new(),
    );
    assert!(status_after.is_fully_installed);
    assert!(status_after.missing_events.is_empty());

    // Second install is idempotent
    let res2 = AntigravityHooksInstaller::install_with_env(
        Some(&path_str),
        Some("/Applications/Tether.app/Contents/Helpers/tether"),
        &HashMap::new(),
        TetherTime::now(),
    )
    .unwrap();
    assert!(!res2.changed);
    assert!(res2.backup_path.is_none());
}

// MARK: - 13. Antigravity Desktop SSH Remote Project Discovery & gitFolder Support

struct MockSshRunner {
    stdout: String,
}

#[async_trait::async_trait]
impl ProcessRunning for MockSshRunner {
    async fn run(
        &self,
        _executable_path: &str,
        _arguments: &[String],
        _environment: &HashMap<String, String>,
        _current_directory: Option<&str>,
        _timeout_ms: u64,
    ) -> Result<ProcessOutput, String> {
        Ok(ProcessOutput {
            exit_code: 0,
            stdout: self.stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        })
    }

    fn launch_detached(
        &self,
        _executable_path: &str,
        _arguments: &[String],
        _environment: &HashMap<String, String>,
        _current_directory: Option<&str>,
    ) -> Result<i32, String> {
        Ok(0)
    }

    async fn spawn_and_read_line(
        &self,
        _executable_path: &str,
        _arguments: &[String],
        _environment: &HashMap<String, String>,
        _current_directory: Option<&str>,
        _timeout_ms: u64,
        _match_line: Box<dyn for<'a> Fn(&'a str) -> bool + Send + Sync>,
    ) -> Result<SpawnedLineResult, String> {
        Ok(SpawnedLineResult {
            matched_line: None,
            pid: 0,
            exited_with_code: Some(0),
        })
    }
}

#[tokio::test]
async fn test_antigravity_remote_ssh_projects_and_git_folder_discovery() {
    let dir = TempDir::new().unwrap();
    let app_support = dir.path().join("Antigravity");
    fs::create_dir_all(&app_support).unwrap();
    fs::write(
        app_support.join("ssh_windows.json"),
        r#"{"version":1,"windows":[{"host":"dev-l40s-box"}]}"#,
    )
    .unwrap();

    let remote_projects_json = r#"[
        {"id":"p-1","name":"serving_codebase","projectResources":{"resources":[{"folderUri":"file:///workspace/repos/serving_codebase"}]}},
        {"id":"p-2","name":"live_row_gr","projectResources":{"resources":[{"gitFolder":{"folderUri":"file:///workspace/repos/live_row_gr","allowWrite":true}}]}},
        {"id":"outside-of-project","name":"Outside of Project"},
        {"id":"default-cli-project","name":"CLI Project"}
    ]"#;

    let mut cfg = AntigravityConfig::from_env(HashMap::new());
    cfg.daemon_directory = dir.path().join("empty_daemon");
    cfg.summaries_database_path = dir.path().join("missing.db").to_string_lossy().to_string();
    cfg.app_support_directory = app_support;
    cfg.process_runner = Arc::new(MockSshRunner {
        stdout: remote_projects_json.to_string(),
    });
    let adapter = AntigravityAdapter::new(cfg);

    let (targets, _warnings) = adapter.discover_targets().await;
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().any(|t| {
        t.agent_type == AgentType::Antigravity
            && t.environment_mode == EnvironmentMode::ClientSsh
            && t.ssh_host.as_deref() == Some("dev-l40s-box")
            && t.project_name == "serving_codebase"
            && t.workspace_path == "/workspace/repos/serving_codebase"
    }));
    assert!(targets.iter().any(|t| {
        t.agent_type == AgentType::Antigravity
            && t.environment_mode == EnvironmentMode::ClientSsh
            && t.ssh_host.as_deref() == Some("dev-l40s-box")
            && t.project_name == "live_row_gr"
            && t.workspace_path == "/workspace/repos/live_row_gr"
    }));
}

#[tokio::test]
async fn test_antigravity_remote_ssh_wild_sessions_discovery() {
    let dir = TempDir::new().unwrap();
    let app_support = dir.path().join("Antigravity");
    fs::create_dir_all(&app_support).unwrap();
    fs::write(
        app_support.join("ssh_windows.json"),
        r#"{"version":1,"windows":[{"host":"dev-l40s-box"}]}"#,
    )
    .unwrap();

    let remote_sessions_json = r#"{
        "rpc": {
            "ssh-conv-live-1": {
                "summary": "Remote L40S Training Run",
                "status": "CASCADE_RUN_STATUS_RUNNING",
                "lastModifiedTime": "2026-12-01T02:39:16.000Z",
                "workspaces": [{"workspaceFolderAbsoluteUri": "file:///workspace/repos/live_row_gr"}],
                "trajectoryMetadata": {"projectId": "proj-remote-1"}
            },
            "ssh-sub-ignored": {
                "summary": "Subagent",
                "status": "CASCADE_RUN_STATUS_IDLE",
                "trajectoryMetadata": {"nestingDepth": 1}
            }
        },
        "db": [
            {
                "conversation_id": "ssh-conv-db-2",
                "title": "TTP MixRank Ablation",
                "preview": "Comparing feature weights...",
                "last_modified_time": "2026-12-01 01:58:35.038739732+00:00",
                "workspace_uris": "[\"file:///workspace/repos/ttp_gr\"]",
                "status": "CASCADE_RUN_STATUS_IDLE",
                "project_id": "proj-remote-2",
                "killed": false
            }
        ]
    }"#;

    let mut cfg = AntigravityConfig::from_env(HashMap::new());
    cfg.daemon_directory = dir.path().join("empty_daemon");
    cfg.summaries_database_path = dir.path().join("missing.db").to_string_lossy().to_string();
    cfg.app_support_directory = app_support;
    cfg.process_runner = Arc::new(MockSshRunner {
        stdout: remote_sessions_json.to_string(),
    });
    let adapter = AntigravityAdapter::new(cfg);

    let (sessions, _warnings) = adapter.discover_wild_sessions().await;
    assert_eq!(sessions.len(), 2);
    let live = sessions
        .iter()
        .find(|s| s.external_session_id == "ssh-conv-live-1")
        .expect("live remote SSH session found");
    assert_eq!(live.environment_mode, EnvironmentMode::ClientSsh);
    assert_eq!(live.ssh_host.as_deref(), Some("dev-l40s-box"));
    assert_eq!(live.workspace_path.as_deref(), Some("/workspace/repos/live_row_gr"));
    assert_eq!(live.state, SessionState::Running);

    let from_db = sessions
        .iter()
        .find(|s| s.external_session_id == "ssh-conv-db-2")
        .expect("db remote SSH session found");
    assert_eq!(from_db.environment_mode, EnvironmentMode::ClientSsh);
    assert_eq!(from_db.ssh_host.as_deref(), Some("dev-l40s-box"));
    assert_eq!(from_db.title, "TTP MixRank Ablation");
    assert_eq!(from_db.workspace_path.as_deref(), Some("/workspace/repos/ttp_gr"));
}

// MARK: - 14. Migration v3 Strict 1:1 Deduplication Upgrade

#[test]
fn test_migration_v3_deduplicates_shared_reminder_list_and_enforces_unique() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("legacy_v2.sqlite");

    // 1. Create a v2 database with a pre-existing N:1 mapping (two projects -> same reminder_list_id)
    {
        let mut conn = rusqlite::Connection::open(&db_path).unwrap();
        let v1_v2 = &DatabaseMigrator::default_migrations()[..2];
        DatabaseMigrator::migrate(&mut conn, v1_v2).unwrap();

        let now = TetherTime::format_iso8601(TetherTime::now());
        conn.execute(
            "INSERT INTO projects (id, name, color_or_icon, pinned, post_actions_json, created_at, updated_at)
             VALUES (?1, ?2, '#2d6cdf', 0, '{}', ?3, ?3)",
            rusqlite::params!["proj-1", "ttp_gr", now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, color_or_icon, pinned, post_actions_json, created_at, updated_at)
             VALUES (?1, ?2, '#4d8b6f', 0, '{}', ?3, ?3)",
            rusqlite::params!["proj-2", "ttp_mixrank", now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders_project_mappings (project_id, reminder_list_id, reminder_list_name, enabled)
             VALUES ('proj-1', 'shared-list-1', 'TTP MixRank', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO reminders_project_mappings (project_id, reminder_list_id, reminder_list_name, enabled)
             VALUES ('proj-2', 'shared-list-1', 'TTP MixRank', 1)",
            [],
        )
        .unwrap();
    }

    // 2. Opening with TetherStore applies Migration v3: deduplicates to 1 row & creates UNIQUE index
    let store = TetherStore::open(db_path.to_str()).unwrap();
    let mappings = store.list_reminders_mappings().unwrap();
    assert_eq!(mappings.len(), 1);
    assert_eq!(mappings[0].project_id, "proj-1");
    assert_eq!(mappings[0].reminder_list_id, "shared-list-1");

    // 3. Re-attempting to bind proj-2 to the same list fails with ReminderListAlreadyBound
    let err = store
        .upsert_reminders_mapping(&RemindersProjectMapping {
            project_id: "proj-2".to_string(),
            reminder_list_id: "shared-list-1".to_string(),
            reminder_list_name: "TTP MixRank".to_string(),
            enabled: true,
            last_synced_at: None,
        })
        .unwrap_err();
    assert!(matches!(err, StorageError::ReminderListAlreadyBound { .. }));

    // 4. ReminderItem deserializes both JSON booleans and legacy ObjC 0/1 NSNumber ints
    let items: Vec<ReminderItem> = serde_json::from_str(
        r#"[
            {"id":"r1","list_id":"l1","title":"A","completed":1,"priority":0},
            {"id":"r2","list_id":"l1","title":"B","completed":0,"priority":5},
            {"id":"r3","list_id":"l1","title":"C","completed":true,"priority":1}
        ]"#,
    )
    .unwrap();
    assert!(items[0].completed);
    assert!(!items[1].completed);
    assert!(items[2].completed);
}

// MARK: - 15. Subtask Mounting, Project Alignment, Cycle Guard & Parent Delete Promotion

#[test]
fn test_subtask_mounting_cycle_prevention_and_parent_delete_promotion() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("subtasks.sqlite");
    let store = TetherStore::open(db_path.to_str()).unwrap();
    let hub = HubService::with_defaults(store.clone());

    let proj_a = hub
        .create_project(None, "Project A".to_string(), "#2563eb".to_string(), None, false, PostActions::default())
        .unwrap();
    let proj_b = hub
        .create_project(None, "Project B".to_string(), "#10b981".to_string(), None, false, PostActions::default())
        .unwrap();

    let parent = hub
        .create_task(None, Some(proj_a.id.clone()), "Parent Task".to_string(), String::new(), TaskPriority::P1, vec![], None, vec![], PostActions::default())
        .unwrap();
    let child = hub
        .create_task(None, Some(proj_b.id.clone()), "Child Task".to_string(), String::new(), TaskPriority::P2, vec![], None, vec![], PostActions::default())
        .unwrap();
    let grandchild = hub
        .create_task(None, Some(proj_a.id.clone()), "Grandchild Task".to_string(), String::new(), TaskPriority::P2, vec![], None, vec![], PostActions::default())
        .unwrap();

    // 1. Mount child under parent -> child aligns to parent's project
    let mounted_child = hub.set_task_parent(&child.id, Some(&parent.id)).unwrap();
    assert_eq!(mounted_child.parent_task_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(mounted_child.project_id.as_deref(), Some(proj_a.id.as_str()));

    // 2. Mount grandchild under child
    let mounted_gc = hub.set_task_parent(&grandchild.id, Some(&child.id)).unwrap();
    assert_eq!(mounted_gc.parent_task_id.as_deref(), Some(child.id.as_str()));

    // 3. Reject self-parenting and cycle (parent -> grandchild)
    assert!(hub.set_task_parent(&parent.id, Some(&parent.id)).is_err());
    assert!(hub.set_task_parent(&parent.id, Some(&grandchild.id)).is_err());

    // 4. Unmount grandchild back to top-level
    let promoted = hub.set_task_parent(&grandchild.id, None).unwrap();
    assert!(promoted.parent_task_id.is_none());

    // 5. Deleting parent promotes remaining child cleanly (ON DELETE SET NULL)
    hub.delete_task(&parent.id).unwrap();
    let surviving_child = store.get_task(&child.id).unwrap().expect("child still exists");
    assert!(surviving_child.parent_task_id.is_none());
}

// MARK: - 16. Antigravity Dispatch via ConversationService (Local + Remote SSH)

#[tokio::test]
async fn test_antigravity_dispatch_conversation_service_and_remote_ssh() {
    let dir = TempDir::new().unwrap();
    let daemon_dir = dir.path().join("daemon");
    fs::create_dir_all(&daemon_dir).unwrap();
    fs::write(
        daemon_dir.join("hub_local.json"),
        r#"{"pid":88888,"httpPort":41234,"csrfToken":"tok-local"}"#,
    )
    .unwrap();

    // 1. Local dispatch calls product.v1.ConversationService/CreateConversation
    let mut responses = HashMap::new();
    responses.insert(
        "CreateConversation".to_string(),
        (200, serde_json::json!({ "conversation": { "id": "conv-local-created-1" } })),
    );
    let mut cfg = AntigravityConfig::from_env(HashMap::new());
    cfg.daemon_directory = daemon_dir;
    cfg.summaries_database_path = dir.path().join("missing.db").to_string_lossy().to_string();
    cfg.app_support_directory = dir.path().join("empty_app_support");
    cfg.pid_is_alive = Arc::new(|pid| pid == 88888);
    cfg.http_transport = Arc::new(MockHttp { responses });
    cfg.process_runner = Arc::new(MockSshRunner {
        stdout: r#"{"conversation":{"id":"conv-ssh-created-2"}}"#.to_string(),
    });
    let adapter = AntigravityAdapter::new(cfg);

    let local_target = WorkspaceTarget::new(
        "proj-1",
        "Local Target",
        AgentType::Antigravity,
        EnvironmentMode::Local,
    );
    let local_res = adapter
        .dispatch_session(&SessionDispatchRequest {
            task: TodoTask::new("Fix bug"),
            target: local_target,
            label: "Fix bug".to_string(),
            prompt: "Please investigate".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(local_res.external_session_id, "conv-local-created-1");
    assert_eq!(local_res.environment_mode, EnvironmentMode::Local);

    // 2. Remote SSH target dispatches via SSH to remote Antigravity ConversationService
    let mut ssh_target = WorkspaceTarget::new(
        "proj-2",
        "ttp_gr (SSH: dev-l40s-box)",
        AgentType::Antigravity,
        EnvironmentMode::ClientSsh,
    );
    ssh_target.ssh_host = Some("dev-l40s-box".to_string());
    ssh_target.agent_project_id = Some("proj-uuid-ttp".to_string());
    ssh_target.workspace_path = "/workspace/repos/ttp_gr".to_string();

    let ssh_res = adapter
        .dispatch_session(&SessionDispatchRequest {
            task: TodoTask::new("Optimize throughput"),
            target: ssh_target,
            label: "Optimize throughput".to_string(),
            prompt: "比较吞吐并输出报告".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(ssh_res.external_session_id, "conv-ssh-created-2");
    assert_eq!(ssh_res.environment_mode, EnvironmentMode::ClientSsh);
    assert_eq!(ssh_res.ssh_host.as_deref(), Some("dev-l40s-box"));
}

#[tokio::test]
async fn test_antigravity_dispatch_omits_target_label_title_so_agent_auto_titles() {
    struct CapturingHttp {
        bodies: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    }
    #[async_trait::async_trait]
    impl HttpTransport for CapturingHttp {
        async fn post_json(
            &self,
            _url: &str,
            _headers: &[(String, String)],
            body: &[u8],
        ) -> Result<HttpResponseData, String> {
            let parsed: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            self.bodies.lock().unwrap().push(parsed);
            Ok(HttpResponseData {
                status: 200,
                body: serde_json::to_vec(&serde_json::json!({
                    "conversation": { "id": "conv-auto-title" }
                }))
                .unwrap(),
            })
        }
    }

    let dir = TempDir::new().unwrap();
    let daemon_dir = dir.path().join("daemon");
    fs::create_dir_all(&daemon_dir).unwrap();
    fs::write(
        daemon_dir.join("hub_local.json"),
        r#"{"pid":88889,"httpPort":41235,"csrfToken":"tok-local"}"#,
    )
    .unwrap();

    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut cfg = AntigravityConfig::from_env(HashMap::new());
    cfg.daemon_directory = daemon_dir;
    cfg.summaries_database_path = dir.path().join("missing.db").to_string_lossy().to_string();
    cfg.app_support_directory = dir.path().join("empty_app_support");
    cfg.pid_is_alive = Arc::new(|pid| pid == 88889);
    cfg.http_transport = Arc::new(CapturingHttp {
        bodies: Arc::clone(&captured),
    });
    let adapter = AntigravityAdapter::new(cfg);

    let store = TetherStore::open(Some(":memory:")).unwrap();
    let adapter_hub = Arc::new(AdapterHub::new(adapter, CodexAdapter::default()));
    let hub = HubService::new(store, Arc::new(NoopHandoffExecutor), adapter_hub, None);
    let proj = hub
        .create_project(None, "ue_service_to_lib".into(), "#2563eb".into(), None, false, PostActions::default())
        .unwrap();
    let mut target = WorkspaceTarget::new(
        &proj.id,
        "ue_service_to_lib (SSH: byted-dev-l40s-container)",
        AgentType::Antigravity,
        EnvironmentMode::Local,
    );
    target.workspace_path = "/workspace/ue_service_to_lib".to_string();
    let target = hub.upsert_target(target).unwrap();
    let task = hub
        .create_task(
            Some(proj.id.clone()),
            None,
            "UE 技术分享".into(),
            "整理当前直播电商和视频电商 UE 获取流程".into(),
            TaskPriority::P2,
            Vec::new(),
            None,
            Vec::new(),
            PostActions::default(),
        )
        .unwrap();

    // 1. Dispatch without explicit label: must NOT send target.label as title
    let (sess1, _, _) = hub
        .dispatch_session(&task.id, Some(&target.id), None, None, ActionActor::Human)
        .await
        .unwrap();
    assert_eq!(sess1.label, "");

    // 2. Dispatch with explicit label: must send it as title
    let (sess2, _, _) = hub
        .dispatch_session(
            &task.id,
            Some(&target.id),
            None,
            Some("UE 链路梳理"),
            ActionActor::Human,
        )
        .await
        .unwrap();
    assert_eq!(sess2.label, "UE 链路梳理");

    let bodies = captured.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].get("title").is_none(), "expected no forced title when label omitted: {:?}", bodies[0]);
    assert_eq!(bodies[1].get("title").and_then(|v| v.as_str()), Some("UE 链路梳理"));
}

// MARK: - 16. Blocked State Stickiness, N:M Multi-Task Bindings & AI Session Context

#[tokio::test]
async fn test_blocked_state_stickiness_multi_task_bindings_and_ai_context() {
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let hub = HubService::with_defaults(store);

    let task_a = hub
        .create_task(
            None,
            None,
            "Train Model A".to_string(),
            "Run GPU training".to_string(),
            TaskPriority::P1,
            Vec::new(),
            None,
            Vec::new(),
            PostActions::default(),
        )
        .unwrap();
    let task_b = hub
        .create_task(
            None,
            None,
            "Deploy Model B".to_string(),
            "Rollout canary".to_string(),
            TaskPriority::P2,
            Vec::new(),
            None,
            Vec::new(),
            PostActions::default(),
        )
        .unwrap();

    // 1. Unbound session context returns bound = false
    let ctx_unbound = hub
        .handle(IpcRequest::new(
            "mcp_get_session_context",
            serde_json::json!({ "external_session_id": "conv-shared-1", "agent_type": "antigravity" })
                .as_object()
                .unwrap()
                .clone(),
        ))
        .await;
    assert!(ctx_unbound.ok);
    assert_eq!(ctx_unbound.result.unwrap()["bound"], false);

    // 2. Bind the SAME session to BOTH task_a and task_b via MCP
    let bind_a = hub
        .handle(IpcRequest::new(
            "mcp_bind_session",
            serde_json::json!({
                "task_id_or_title": task_a.id,
                "external_session_id": "conv-shared-1",
                "agent_type": "antigravity"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(bind_a.ok, "bind_a failed: {:?}", bind_a.error);

    let bind_b = hub
        .handle(IpcRequest::new(
            "mcp_bind_session",
            serde_json::json!({
                "task_id_or_title": task_b.id,
                "external_session_id": "conv-shared-1",
                "agent_type": "antigravity"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(bind_b.ok, "bind_b failed: {:?}", bind_b.error);

    // Both tasks should now be InProgress
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::InProgress
    );
    assert_eq!(
        hub.store.get_task(&task_b.id).unwrap().unwrap().status,
        TaskStatus::InProgress
    );

    // 3. mcp_get_session_context sees BOTH bound tasks
    let ctx_bound = hub
        .handle(IpcRequest::new(
            "mcp_get_session_context",
            serde_json::json!({ "external_session_id": "conv-shared-1" })
                .as_object()
                .unwrap()
                .clone(),
        ))
        .await;
    assert!(ctx_bound.ok);
    let ctx_val = ctx_bound.result.unwrap();
    assert_eq!(ctx_val["bound"], true);
    assert_eq!(ctx_val["bound_tasks"].as_array().unwrap().len(), 2);

    // 4. Antigravity PreInvocation hook injects context once, then deduplicates unchanged signature
    let hook1 = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-shared-1"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(hook1.ok);
    assert_eq!(hook1.result.as_ref().unwrap()["tether_context"]["should_inject"], true);

    let hook2 = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-shared-1"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(hook2.ok);
    assert_eq!(hook2.result.as_ref().unwrap()["tether_context"]["should_inject"], false);

    // 5. AI updates task_a -> blocked and task_b -> turn_done independently in one MCP call
    let rep_multi = hub
        .handle(IpcRequest::new(
            "mcp_report_status",
            serde_json::json!({
                "external_session_id": "conv-shared-1",
                "agent_type": "antigravity",
                "task_updates": [
                    { "task_id": task_a.id, "state": "blocked", "hint": "Waiting for GPU cluster job #99" },
                    { "task_id": task_b.id, "state": "turn_done", "hint": "Canary config ready for review" }
                ]
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(rep_multi.ok, "rep_multi failed: {:?}", rep_multi.error);
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::Blocked
    );
    assert_eq!(
        hub.store.get_task(&task_b.id).unwrap().unwrap().status,
        TaskStatus::InReview
    );

    // 6. Passive PostToolUse (running) and Stop (turn_done) hooks MUST preserve task_a's Blocked state!
    let post_tool = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PostToolUse",
                "external_session_id": "conv-shared-1"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(post_tool.ok);
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::Blocked
    );

    // 6b. Mid-turn Antigravity PreInvocation (invocationNum > 0, right after tool call) MUST preserve blocked & overrides!
    let mid_turn_pre = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-shared-1",
                "hint": "original user question",
                "raw_payload": r#"{"hookEventName":"PreInvocation","invocationNum":2,"lastUserInput":"original user question"}"#
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(mid_turn_pre.ok);
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::Blocked
    );
    assert_eq!(
        hub.store.get_task(&task_b.id).unwrap().unwrap().status,
        TaskStatus::InReview
    );

    let stop_hook = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "Stop",
                "external_session_id": "conv-shared-1"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(stop_hook.ok);
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::Blocked
    );
    assert_eq!(
        hub.store.get_task(&task_b.id).unwrap().unwrap().status,
        TaskStatus::InReview
    );

    // 7. New user prompt (PreInvocation invocationNum=0 -> running) clears blocked and transitions BOTH tasks together!
    let next_prompt = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-shared-1",
                "raw_payload": r#"{"hookEventName":"PreInvocation","invocationNum":0}"#
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(next_prompt.ok);
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::InProgress
    );
    assert_eq!(
        hub.store.get_task(&task_b.id).unwrap().unwrap().status,
        TaskStatus::InProgress
    );

    // 7b. Single-task session: mcp_report_status(blocked) -> PreInvocation(invocationNum=2) -> Stop MUST stay Blocked and keep blocked hint
    let single_task = hub
        .create_task(
            None,
            None,
            "Single Blocked Task".to_string(),
            String::new(),
            TaskPriority::P1,
            vec![],
            None,
            vec![],
            PostActions::default(),
        )
        .unwrap();
    let single_sess = AgentSession::new(AgentType::Antigravity, "conv-single-blocked");
    hub.store.upsert_session(&single_sess, TetherTime::now()).unwrap();
    hub.store
        .bind_session_with_recompute(&single_sess.id, &single_task.id, TetherTime::now())
        .unwrap();
    let rep_single = hub
        .handle(IpcRequest::new(
            "mcp_report_status",
            serde_json::json!({
                "agent_type": "antigravity",
                "external_session_id": "conv-single-blocked",
                "task_id": single_task.id,
                "state": "blocked",
                "hint": "Waiting on OpenPerf Plan 277"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(rep_single.ok);
    let mid_single = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-single-blocked",
                "hint": "why not blocked?",
                "raw_payload": r#"{"hookEventName":"PreInvocation","invocationNum":2,"lastUserInput":"why not blocked?"}"#
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(mid_single.ok);
    let stop_single = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "Stop",
                "external_session_id": "conv-single-blocked",
                "hint": "why not blocked?"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(stop_single.ok);
    assert_eq!(
        hub.store.get_task(&single_task.id).unwrap().unwrap().status,
        TaskStatus::Blocked
    );
    let persisted_single = hub
        .store
        .get_session_by_external(AgentType::Antigravity, "conv-single-blocked")
        .unwrap()
        .unwrap();
    assert_eq!(persisted_single.state, SessionState::Blocked);
    assert_eq!(persisted_single.last_hint, "Waiting on OpenPerf Plan 277");

    // 8. Unbinding session from task_a ONLY leaves task_b still bound & InProgress
    let sess = hub
        .store
        .get_session_by_external(AgentType::Antigravity, "conv-shared-1")
        .unwrap()
        .unwrap();
    hub.unbind_session_from_task(&sess.id, Some(&task_a.id))
        .unwrap();
    assert_eq!(
        hub.store.get_task(&task_a.id).unwrap().unwrap().status,
        TaskStatus::Backlog
    );
    assert_eq!(
        hub.store.get_task(&task_b.id).unwrap().unwrap().status,
        TaskStatus::InProgress
    );
}

// MARK: - 17. Promoted Side-Topic Discovery & SSH AX Focus Bypass

#[tokio::test]
async fn test_antigravity_promoted_side_topic_discovery_and_ssh_focus() {
    let dir = TempDir::new().unwrap();
    let daemon_dir = dir.path().join("daemon");
    fs::create_dir_all(&daemon_dir).unwrap();
    fs::write(
        daemon_dir.join("hub_54699.json"),
        r#"{"pid":77777,"httpPort":54699,"csrfToken":"tok"}"#,
    )
    .unwrap();

    let mut responses = HashMap::new();
    responses.insert(
        "GetAllCascadeTrajectories".to_string(),
        (
            200,
            serde_json::json!({
                "trajectorySummaries": {
                    "conv-parent-1": {
                        "title": "Original Main Chat",
                        "status": "CASCADE_RUN_STATUS_IDLE"
                    },
                    "conv-promoted-side-2": {
                        "title": "Promoted Side Topic",
                        "status": "CASCADE_RUN_STATUS_RUNNING",
                        "trajectoryMetadata": {
                            "nestingDepth": 0,
                            "parentConversationId": "conv-parent-1"
                        }
                    },
                    "conv-real-subagent-3": {
                        "title": "",
                        "status": "CASCADE_RUN_STATUS_IDLE",
                        "trajectoryMetadata": {
                            "nestingDepth": 1,
                            "parentConversationId": "conv-parent-1"
                        }
                    }
                }
            }),
        ),
    );
    // Even if local SmartFocusConversation would return 200 OK, SSH focus MUST skip it and use AXLink `/c/<id>`
    responses.insert(
        "SmartFocusConversation".to_string(),
        (200, serde_json::json!({})),
    );

    let win_ctrl = Arc::new(MockWindowCtrl {
        ax_calls: Mutex::new(Vec::new()),
        ax_result: true,
    });

    let mut cfg = AntigravityConfig::from_env(HashMap::new());
    cfg.daemon_directory = daemon_dir;
    cfg.summaries_database_path = dir.path().join("missing.db").to_string_lossy().to_string();
    cfg.app_support_directory = dir.path().join("empty_app_support");
    cfg.pid_is_alive = Arc::new(|pid| pid == 77777);
    cfg.http_transport = Arc::new(MockHttp { responses });
    cfg.window_controller = win_ctrl.clone();
    cfg.url_opener = Arc::new(RecordingUrlOpener::new(false));

    let adapter = AntigravityAdapter::new(cfg);

    // 1. Promoted side-topic IS discovered; real subagent (nestingDepth=1) IS excluded
    let (sessions, _) = adapter.discover_wild_sessions().await;
    let ids: Vec<&str> = sessions.iter().map(|s| s.external_session_id.as_str()).collect();
    assert!(ids.contains(&"conv-parent-1"));
    assert!(ids.contains(&"conv-promoted-side-2"));
    assert!(!ids.contains(&"conv-real-subagent-3"));

    // 2. Focusing an SSH session skips local SmartFocusConversation and goes straight to AXLink `/c/<id>`
    let mut ssh_sess = AgentSession::new(AgentType::Antigravity, "conv-promoted-side-2");
    ssh_sess.environment_mode = Some(EnvironmentMode::ClientSsh);
    ssh_sess.ssh_host = Some("dev-box".to_string());
    assert!(adapter.focus_session(&ssh_sess, None).await);

    let calls = win_ctrl.ax_calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0][0], "/c/conv-promoted-side-2");
}

// MARK: - 18. Migration V5 Rebuilds CHECK Constraints & Backfills N:M Bindings

#[test]
fn test_migration_v5_backfills_bindings_and_enables_blocked_state() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("v4_upgrade.sqlite");
    let db_str = db_path.to_str().unwrap();

    // Seed a pre-V5 database (migrations 1..=4)
    {
        let mut v4_migs = DatabaseMigrator::default_migrations();
        v4_migs.retain(|m| m.version <= 4);
        let db = SqliteDatabase::open_with_env(Some(db_str), &HashMap::new(), &v4_migs).unwrap();
        let now_str = TetherTime::format_iso8601(TetherTime::now());
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO todo_tasks (id, title, status, priority, created_at, updated_at)
                 VALUES ('t1', 'Legacy Task', 'in_progress', 'p2', ?1, ?1);",
                rusqlite::params![now_str],
            )?;
            conn.execute(
                "INSERT INTO agent_sessions (id, task_id, agent_type, external_session_id, state, last_active_at, created_at, updated_at)
                 VALUES ('s1', 't1', 'codex', 'ext-legacy-1', 'running', ?1, ?1, ?1);",
                rusqlite::params![now_str],
            )?;
            Ok(())
        })
        .unwrap();
    }

    // Reopen with full V1..=V5 migrations
    let store = TetherStore::open(Some(db_str)).unwrap();
    let sessions = store.list_sessions(Some("t1")).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_session_id, "ext-legacy-1");
    assert_eq!(sessions[0].task_ids, vec!["t1"]);

    // Transitioning to 'blocked' must succeed against rebuilt CHECK constraints
    let evt = SessionStateEvent::new(AgentType::Codex, "ext-legacy-1", SessionState::Blocked);
    let res = store.apply_session_event(&evt, None, "mcp").unwrap();
    assert_eq!(res.session.state, SessionState::Blocked);
    assert_eq!(res.updated_task.unwrap().status, TaskStatus::Blocked);
}

// MARK: - 19. Remote Python Bridge (Hook + MCP) End-to-End over Real Unix Socket

#[cfg(unix)]
#[tokio::test]
async fn test_remote_bridge_python_hook_and_mcp_e2e_over_unix_socket() {
    use std::process::Stdio;
    use tether_core::adapters::TETHER_REMOTE_BRIDGE_PY;
    use tether_core::ipc::{IpcRequest, IpcServer};
    use tokio::io::AsyncWriteExt;
    use tokio::process::Command as TokioCommand;

    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("bridge_e2e.sqlite");
    let sock_path = dir.path().join("tether.sock");
    let bridge_path = dir.path().join("tether-bridge.py");
    fs::write(&bridge_path, TETHER_REMOTE_BRIDGE_PY).unwrap();

    let store = TetherStore::open(db_path.to_str()).unwrap();
    let hub = Arc::new(HubService::with_defaults(store.clone()));

    let task = hub
        .create_task(
            None,
            None,
            "Train L40S Diffusion Model".to_string(),
            "Wait for remote Forge cluster job".to_string(),
            TaskPriority::P1,
            vec![],
            None,
            vec![],
            PostActions::default(),
        )
        .unwrap();

    // Bind a remote SSH Antigravity session to this task
    let mut sess = AgentSession::new(AgentType::Antigravity, "conv-ssh-bridge-1");
    sess.environment_mode = Some(EnvironmentMode::ClientSsh);
    sess.ssh_host = Some("dev-l40s".to_string());
    sess.label = "L40S Trainer".to_string();
    store.upsert_session(&sess, TetherTime::now()).unwrap();
    store
        .bind_session_with_recompute(&sess.id, &task.id, TetherTime::now())
        .unwrap();

    let hub_for_srv = Arc::clone(&hub);
    let server = IpcServer::new(
        sock_path.to_str(),
        Arc::new(move |req: IpcRequest| {
            let h = Arc::clone(&hub_for_srv);
            Box::pin(async move { h.handle(req).await })
        }),
    );
    server.start().unwrap();

    // 1. Hook mode: PreInvocation returns injectSteps.systemMessage containing task title + id
    let mut hook_child = TokioCommand::new("python3")
        .args([
            bridge_path.to_str().unwrap(),
            "hook",
            "--agent",
            "antigravity",
            "--event",
            "PreInvocation",
            "--ssh-host",
            "dev-l40s",
            "--socket",
            sock_path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn python3 hook");
    {
        let mut stdin = hook_child.stdin.take().unwrap();
        stdin
            .write_all(
                br#"{"conversation_id":"conv-ssh-bridge-1","cwd":"/root/repos/model"}"#,
            )
            .await
            .unwrap();
        stdin.shutdown().await.unwrap();
    }
    let hook_out = hook_child.wait_with_output().await.unwrap();
    assert!(
        hook_out.status.success(),
        "hook exit != 0: {}",
        String::from_utf8_lossy(&hook_out.stderr)
    );
    let hook_json: serde_json::Value =
        serde_json::from_slice(&hook_out.stdout).expect("valid hook JSON output");
    let sys_msg = hook_json["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .expect("nested systemMessage string");
    assert!(sys_msg.contains("Train L40S Diffusion Model"));
    assert!(sys_msg.contains(&task.id));

    // 2. Hook mode offline fail-safe: missing socket MUST still exit 0 quickly
    let offline_out = TokioCommand::new("python3")
        .args([
            bridge_path.to_str().unwrap(),
            "hook",
            "--agent",
            "antigravity",
            "--event",
            "Stop",
            "--ssh-host",
            "dev-l40s",
            "--socket",
            dir.path().join("missing.sock").to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(offline_out.status.success(), "offline hook must exit 0");

    // 3. MCP mode: initialize -> tools/list -> tether_get_session_context -> tether_report_status(blocked)
    let mut mcp_child = TokioCommand::new("python3")
        .args([
            bridge_path.to_str().unwrap(),
            "mcp",
            "--ssh-host",
            "dev-l40s",
            "--socket",
            sock_path.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn python3 mcp");
    {
        let mut stdin = mcp_child.stdin.take().unwrap();
        let reqs = [
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            serde_json::json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{
                    "name":"tether_get_session_context",
                    "arguments":{"agent_type":"antigravity","external_session_id":"conv-ssh-bridge-1"}
                }
            }),
            serde_json::json!({
                "jsonrpc":"2.0","id":4,"method":"tools/call",
                "params":{
                    "name":"tether_report_status",
                    "arguments":{
                        "agent_type":"antigravity",
                        "external_session_id":"conv-ssh-bridge-1",
                        "state":"blocked",
                        "hint":"Waiting on Forge training job #992"
                    }
                }
            }),
            serde_json::json!({
                "jsonrpc":"2.0","id":5,"method":"tools/call",
                "params":{
                    "name":"tether_update_milestones",
                    "arguments":{
                        "agent_type":"antigravity",
                        "external_session_id":"conv-ssh-bridge-1",
                        "milestones":"Launched Forge job #992 with lr=3e-4; awaiting eval metrics."
                    }
                }
            }),
        ];
        for r in reqs {
            let line = format!("{}\n", serde_json::to_string(&r).unwrap());
            stdin.write_all(line.as_bytes()).await.unwrap();
        }
        stdin.shutdown().await.unwrap();
    }
    let mcp_out = mcp_child.wait_with_output().await.unwrap();
    assert!(
        mcp_out.status.success(),
        "mcp stderr: {}",
        String::from_utf8_lossy(&mcp_out.stderr)
    );
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("valid jsonrpc line"))
        .collect();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "tether-mcp-remote");
    let tools = lines[1]["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "tether_get_session_context"));
    assert!(tools.iter().any(|t| t["name"] == "tether_report_status"));
    assert!(tools.iter().any(|t| t["name"] == "tether_update_milestones"));

    let ctx_text = lines[2]["result"]["content"][0]["text"].as_str().unwrap();
    let ctx_json: serde_json::Value = serde_json::from_str(ctx_text).unwrap();
    assert_eq!(ctx_json["bound"], true);
    assert_eq!(ctx_json["bound_tasks"][0]["id"], task.id);

    // Verify task transitioned to Blocked and milestones persisted in SQLite
    let updated = store.get_task(&task.id).unwrap().unwrap();
    assert_eq!(updated.status, TaskStatus::Blocked);
    assert_eq!(
        updated.milestones,
        "Launched Forge job #992 with lr=3e-4; awaiting eval metrics."
    );
    assert!(updated.milestones_updated_at.is_some());

    server.stop();
}

// MARK: - 20. Antigravity Hooks + MCP Local Installer, DiscoverySource & SSH ControlPath Length

#[test]
fn test_antigravity_local_hooks_and_mcp_installer_and_discovery_source() {
    use tether_core::adapters::{
        ssh_control_socket_path, AntigravityHooksInstaller, DiscoverySource, WildSession,
    };

    let dir = TempDir::new().unwrap();
    let config_dir = dir.path().join(".gemini").join("config");
    fs::create_dir_all(&config_dir).unwrap();
    let hooks_path = config_dir.join("hooks.json");
    let mcp_path = config_dir.join("mcp_config.json");

    // Pre-populate third-party entries that MUST be preserved
    fs::write(
        &hooks_path,
        r#"{"other-plugin":{"enabled":true,"Stop":[{"command":"echo hi"}]}}"#,
    )
    .unwrap();
    fs::write(
        &mcp_path,
        r#"{"mcpServers":{"existing-mcp":{"command":"npx","args":["foo"]}}}"#,
    )
    .unwrap();

    let env = HashMap::new();
    let hooks_path_str = hooks_path.to_string_lossy().to_string();
    let res1 = AntigravityHooksInstaller::install_with_env(
        Some(&hooks_path_str),
        Some("/usr/local/bin/tether"),
        &env,
        TetherTime::now(),
    )
    .unwrap();
    assert!(res1.changed);
    assert!(res1.backup_path.is_some());

    let status = AntigravityHooksInstaller::inspect_status_with_env(
        Some(&hooks_path_str),
        Some("/usr/local/bin/tether"),
        &env,
    );
    assert!(status.is_fully_installed);
    assert!(status.mcp_installed);
    assert_eq!(status.mcp_config_path, mcp_path.to_string_lossy());

    // Third-party hook & MCP server preserved
    let hooks_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&hooks_path).unwrap()).unwrap();
    assert!(hooks_val.get("other-plugin").is_some());
    assert!(hooks_val.get("tether-sync").is_some());

    let mcp_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&mcp_path).unwrap()).unwrap();
    assert!(mcp_val["mcpServers"].get("existing-mcp").is_some());
    assert!(mcp_val["mcpServers"].get("tether").is_some());

    // Second install is idempotent (changed == false)
    let res2 = AntigravityHooksInstaller::install_with_env(
        Some(&hooks_path_str),
        Some("/usr/local/bin/tether"),
        &env,
        TetherTime::now(),
    )
    .unwrap();
    assert!(!res2.changed);

    // Strongly-typed DiscoverySource classification
    let mk_wild = |src: &str| WildSession {
        id: "w1".to_string(),
        agent_type: AgentType::Antigravity,
        external_session_id: "c1".to_string(),
        title: "T".to_string(),
        environment_mode: EnvironmentMode::Local,
        ssh_host: None,
        workspace_path: None,
        agent_project_id: None,
        environment_id: None,
        state: SessionState::Running,
        last_active_at: TetherTime::now(),
        last_hint: String::new(),
        source: src.to_string(),
    };
    assert_eq!(mk_wild("ls_rpc").discovery_source(), DiscoverySource::LiveRpc);
    assert_eq!(
        mk_wild("ssh_rpc:gpu-dev-l40s-container").discovery_source(),
        DiscoverySource::LiveRpc
    );
    assert_eq!(
        mk_wild("conversation_summaries").discovery_source(),
        DiscoverySource::Database
    );
    assert_eq!(
        mk_wild("ssh_db:gpu-dev-l40s-container").discovery_source(),
        DiscoverySource::Database
    );

    // macOS Unix socket sun_path limit (104 bytes) safety even for very long SSH hostnames
    let long_host = format!("user@{}.internal.corp.example.com", "a".repeat(120));
    let ctl = ssh_control_socket_path(&long_host);
    let ctl_str = ctl.to_string_lossy();
    #[cfg(unix)]
    assert!(ctl_str.len() < 64, "control path too long: {}", ctl_str);
    #[cfg(windows)]
    {
        let fname = ctl.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(fname.len() < 40, "control filename too long: {}", ctl_str);
    }
}

// MARK: - 21. Task Milestones (V6 Migration, MCP Write/Append/Edit, Multi-Task Guard & Context Prompt)

#[tokio::test]
async fn test_task_milestones_migration_mcp_and_report_status() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("v5_to_v6.sqlite");
    let db_str = db_path.to_str().unwrap();

    // 1. Seed a V5 database (without milestones columns) and verify V6 migration upgrades cleanly
    {
        let mut v5_migs = DatabaseMigrator::default_migrations();
        v5_migs.retain(|m| m.version <= 5);
        let db = SqliteDatabase::open_with_env(Some(db_str), &HashMap::new(), &v5_migs).unwrap();
        let now_str = TetherTime::format_iso8601(TetherTime::now());
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO todo_tasks (id, title, status, priority, created_at, updated_at)
                 VALUES ('t-v5', 'V5 Legacy Task', 'in_progress', 'p1', ?1, ?1);",
                rusqlite::params![now_str],
            )?;
            Ok(())
        })
        .unwrap();
    }

    let store = TetherStore::open(Some(db_str)).unwrap();
    let migrated = store.get_task("t-v5").unwrap().unwrap();
    assert_eq!(migrated.milestones, "");
    assert_eq!(migrated.milestones_updated_at, None);

    let hub = HubService::with_defaults(store.clone());

    // Bind a session to t-v5
    let bind_resp = hub
        .handle(IpcRequest::new(
            "mcp_bind_session",
            serde_json::json!({
                "task_id_or_title": "t-v5",
                "external_session_id": "conv-ms-1",
                "agent_type": "antigravity"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(bind_resp.ok, "{:?}", bind_resp.error);

    // 2. Write initial milestone via mcp_update_milestones using only external_session_id (auto-resolves single bound task)
    let write_resp = hub
        .handle(IpcRequest::new(
            "mcp_update_milestones",
            serde_json::json!({
                "external_session_id": "conv-ms-1",
                "agent_type": "antigravity",
                "milestones": "Milestone 1: Root cause isolated to stale cache key."
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(write_resp.ok, "{:?}", write_resp.error);
    let after_write = store.get_task("t-v5").unwrap().unwrap();
    assert_eq!(
        after_write.milestones,
        "Milestone 1: Root cause isolated to stale cache key."
    );
    assert!(after_write.milestones_updated_at.is_some());
    assert_eq!(after_write.status, TaskStatus::InProgress);

    // 3. Append a second milestone
    let append_resp = hub
        .handle(IpcRequest::new(
            "mcp_update_milestones",
            serde_json::json!({
                "task_id": "t-v5",
                "mode": "append",
                "milestones": "Milestone 2: Fix landed and unit tests pass."
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(append_resp.ok, "{:?}", append_resp.error);
    let after_append = store.get_task("t-v5").unwrap().unwrap();
    assert_eq!(
        after_append.milestones,
        "Milestone 1: Root cause isolated to stale cache key.\n\nMilestone 2: Fix landed and unit tests pass."
    );

    // 4. Context & prompt expose milestones and milestone cadence guidance
    let ctx_resp = hub
        .handle(IpcRequest::new(
            "mcp_get_session_context",
            serde_json::json!({
                "external_session_id": "conv-ms-1",
                "agent_type": "antigravity"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(ctx_resp.ok);
    let ctx_val = ctx_resp.result.unwrap();
    assert_eq!(
        ctx_val["bound_tasks"][0]["milestones"],
        after_append.milestones
    );
    assert!(ctx_val["bound_tasks"][0]["milestones_updated_at"].is_string());
    let prompt = ctx_val["context_prompt"].as_str().unwrap();
    assert!(prompt.contains("tether_update_milestones"));
    assert!(prompt.contains("meaningful milestones"));

    // 5. Update status + revise milestones together via mcp_report_status
    let report_resp = hub
        .handle(IpcRequest::new(
            "mcp_report_status",
            serde_json::json!({
                "external_session_id": "conv-ms-1",
                "agent_type": "antigravity",
                "state": "turn_done",
                "milestones": "Consolidated: Root cause fixed, PR #42 ready for review."
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(report_resp.ok, "{:?}", report_resp.error);
    let after_report = store.get_task("t-v5").unwrap().unwrap();
    assert_eq!(after_report.status, TaskStatus::InReview);
    assert_eq!(
        after_report.milestones,
        "Consolidated: Root cause fixed, PR #42 ready for review."
    );

    // 6. Multi-task session guard: when 2 tasks share one session, omitting task_id must fail cleanly
    let task2 = hub
        .create_task(
            Some("t-v6-2".to_string()),
            None,
            "Second Shared Task".to_string(),
            String::new(),
            TaskPriority::P2,
            Vec::new(),
            None,
            Vec::new(),
            PostActions::default(),
        )
        .unwrap();
    let bind2 = hub
        .handle(IpcRequest::new(
            "mcp_bind_session",
            serde_json::json!({
                "task_id_or_title": task2.id,
                "external_session_id": "conv-ms-1",
                "agent_type": "antigravity"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(bind2.ok);

    let ambiguous = hub
        .handle(IpcRequest::new(
            "mcp_update_milestones",
            serde_json::json!({
                "external_session_id": "conv-ms-1",
                "milestones": "Should not know which task"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(!ambiguous.ok);
    assert!(ambiguous.error.unwrap().contains("Multiple tasks"));

    // Passing explicit task_id succeeds on multi-task session
    let explicit = hub
        .handle(IpcRequest::new(
            "mcp_update_milestones",
            serde_json::json!({
                "task_id": "t-v6-2",
                "milestones": "Task 2 design approved."
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(explicit.ok);
    assert_eq!(
        store.get_task("t-v6-2").unwrap().unwrap().milestones,
        "Task 2 design approved."
    );

    // Clearing milestones with empty string resets milestones_updated_at to None
    let clear_resp = hub
        .handle(IpcRequest::new(
            "mcp_update_milestones",
            serde_json::json!({
                "task_id": "t-v6-2",
                "milestones": ""
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(clear_resp.ok);
    let cleared = store.get_task("t-v6-2").unwrap().unwrap();
    assert_eq!(cleared.milestones, "");
    assert_eq!(cleared.milestones_updated_at, None);
}

#[tokio::test]
async fn test_notification_human_readable_formatting_and_xml_sanitization() {
    let mut rule = HandoffRule::new(HandoffScope::Global, None, HandoffTrigger::OnTurnDone);
    rule.actions = vec![HandoffAction::Notify {
        mode: NotifyMode::Banner,
        sound: false,
    }];
    rule.conditions = HandoffConditions::new(false, false);

    // 1. Unbound remote SSH session in generic /workspace with raw botmux XML hint
    let mut sess = AgentSession::new(AgentType::Antigravity, "conv-botmux-1");
    sess.ssh_host = Some("byted-dev-l40s-container".to_string());
    sess.workspace_path = Some("/workspace".to_string());
    sess.last_hint = "<session_id>fae4c484-2e02-46b5-9e55-36366c8d142b</session_id>\n\n<botmux_reminder>规则</botmux_reminder>\n\n<user_message>\n这个实验配置跨机房调度 https://libra-sg.tiktok-row.net/libra/flight/72573504/report/main @鲁班零号\n</user_mes".to_string();

    let notif = Arc::new(InMemoryNotificationDispatcher::new(true));
    let exec = HandoffExecutor::new(
        notif.clone(),
        Arc::new(RecordingUrlOpener::new(true)),
        Arc::new(RecordingSessionFocuser::new(true)),
        Arc::new(FixedEnvironmentMonitor::default()),
    );
    let res = exec
        .execute(
            &[HandoffTrigger::OnTurnDone],
            HandoffContext {
                project: None,
                task: None,
                session: Some(sess),
                sibling_sessions: Vec::new(),
                environment: HandoffEnvironment::default(),
            },
            None,
            &[rule.clone()],
            Some("evt-botmux"),
        )
        .await;
    let payload = res.dispatched_notification.expect("notification dispatched");
    assert_eq!(payload.title, "本轮完成 · byted-dev-l40s-container");
    assert_eq!(payload.subtitle.as_deref(), Some("Antigravity · /workspace"));
    assert_eq!(
        payload.body,
        "这个实验配置跨机房调度 https://libra-sg.tiktok-row.net/libra/flight/72573504/report/main @鲁班零号"
    );
    assert!(!payload.body.contains("<session_id>"));

    // 2. Named repo workspace + Markdown AI reply gets cleanly formatted
    let mut sess2 = AgentSession::new(AgentType::Antigravity, "conv-repo-1");
    sess2.ssh_host = Some("byted-dev-l40s-container".to_string());
    sess2.workspace_path = Some("/workspace/repos/live_ttp_gr".to_string());
    sess2.last_hint = "**已修复放量卡住问题**\n\n### 关键结论\n- 已更新 [配置文档](https://example.com/doc)".to_string();
    let res2 = exec
        .execute(
            &[HandoffTrigger::OnTurnDone],
            HandoffContext {
                project: None,
                task: None,
                session: Some(sess2),
                sibling_sessions: Vec::new(),
                environment: HandoffEnvironment::default(),
            },
            None,
            &[rule],
            Some("evt-repo"),
        )
        .await;
    let payload2 = res2.dispatched_notification.expect("notification dispatched");
    assert_eq!(payload2.title, "本轮完成 · live_ttp_gr");
    assert_eq!(
        payload2.subtitle.as_deref(),
        Some("Antigravity (SSH: byted-dev-l40s-container)")
    );
    assert_eq!(payload2.body, "已修复放量卡住问题\n关键结论\n• 已更新 配置文档");
}

#[tokio::test]
async fn test_ai_notification_summary_toggle_mcp_flow_and_trailing_stop_dedupe() {
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let notif = Arc::new(InMemoryNotificationDispatcher::new(true));
    let exec = Arc::new(HandoffExecutor::new(
        notif.clone(),
        Arc::new(RecordingUrlOpener::new(true)),
        Arc::new(RecordingSessionFocuser::new(true)),
        Arc::new(FixedEnvironmentMonitor::default()),
    ));
    // Enable global OnTurnDone notification without background/DND suppression for test determinism
    let mut turn_rule = HandoffRule::new(HandoffScope::Global, None, HandoffTrigger::OnTurnDone);
    turn_rule.actions = vec![HandoffAction::Notify {
        mode: NotifyMode::Banner,
        sound: false,
    }];
    turn_rule.conditions = HandoffConditions::new(false, false);
    store.upsert_rule(&turn_rule).unwrap();

    let hub = HubService::new(store.clone(), exec, Arc::new(AdapterHub::default()), None);

    // Default toggle is enabled (true)
    assert!(store.is_ai_notification_summary_enabled());

    // 1. Unbound Antigravity PreInvocation injects notification summary prompt once, then deduplicates
    let pre1 = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-ai-sum-1",
                "ssh_host": "byted-dev-l40s-container",
                "cwd": "/workspace"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(pre1.ok);
    let ctx1 = &pre1.result.as_ref().unwrap()["tether_context"];
    assert_eq!(ctx1["should_inject"], true);
    assert!(ctx1["context_prompt"]
        .as_str()
        .unwrap()
        .contains("tether_report_status"));

    let pre2 = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-ai-sum-1"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(pre2.ok);
    assert_eq!(pre2.result.as_ref().unwrap()["tether_context"]["should_inject"], false);

    // 2. AI reports concise summary + short topic label via MCP before finishing
    let rep = hub
        .handle(IpcRequest::new(
            "mcp_report_status",
            serde_json::json!({
                "external_session_id": "conv-ai-sum-1",
                "agent_type": "antigravity",
                "state": "turn_done",
                "label": "实验 72573504 跨机房调度",
                "hint": "已定位未放量原因：缺少 sg->us 目标机房路由配额，已给出修复配置"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(rep.ok);
    hub.drain_pending_handoffs().await;

    let dispatched = notif.take_dispatched();
    assert_eq!(dispatched.len(), 1);
    assert_eq!(dispatched[0].title, "本轮完成 · 实验 72573504 跨机房调度");
    assert_eq!(
        dispatched[0].subtitle.as_deref(),
        Some("Antigravity (SSH: byted-dev-l40s-container)")
    );
    assert_eq!(
        dispatched[0].body,
        "已定位未放量原因：缺少 sg->us 目标机房路由配额，已给出修复配置"
    );

    // 3. Trailing passive Stop hook MUST NOT overwrite the AI summary or fire a duplicate notification
    let stop_hook = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "Stop",
                "external_session_id": "conv-ai-sum-1",
                "hint": "<session_id>raw-xml</session_id><user_message>原始用户提问</user_message>"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(stop_hook.ok);
    hub.drain_pending_handoffs().await;
    let after_stop = notif.take_dispatched();
    assert_eq!(
        after_stop.len(),
        1,
        "Stop hook after MCP report must not duplicate notification; stop_hook={:?}, after_stop={:?}",
        stop_hook,
        after_stop
    );
    let sess = store
        .get_session_by_external(AgentType::Antigravity, "conv-ai-sum-1")
        .unwrap()
        .unwrap();
    assert_eq!(
        sess.last_hint,
        "已定位未放量原因：缺少 sg->us 目标机房路由配额，已给出修复配置"
    );

    // 4. Disabling toggle via IPC suppresses unbound context injection
    let toggle_off = hub
        .handle(IpcRequest::new(
            "set_app_settings",
            serde_json::json!({ "ai_notification_summary": false })
                .as_object()
                .unwrap()
                .clone(),
        ))
        .await;
    assert!(toggle_off.ok);
    assert_eq!(toggle_off.result.as_ref().unwrap()["ai_notification_summary"], false);
    assert!(!store.is_ai_notification_summary_enabled());

    let pre_off = hub
        .handle(IpcRequest::new(
            "ingest_hook_event",
            serde_json::json!({
                "agent_type": "antigravity",
                "event_name": "PreInvocation",
                "external_session_id": "conv-ai-sum-2"
            })
            .as_object()
            .unwrap()
            .clone(),
        ))
        .await;
    assert!(pre_off.ok);
    assert_eq!(pre_off.result.as_ref().unwrap()["tether_context"]["should_inject"], false);
}

#[test]
fn test_moving_task_project_cascades_subtasks_and_cleans_up_reminders_without_duplicating() {
    let store = TetherStore::open(Some(":memory:")).unwrap();
    let hub = HubService::with_defaults(store.clone());

    let proj_a = store.create_project(&Project::new("SourceProject")).unwrap();
    let proj_b = store.create_project(&Project::new("TargetProject")).unwrap();

    let mock_backend = Arc::new(MockRemindersBackend::default());
    *mock_backend.auth.lock().unwrap() = RemindersAuthStatus::Authorized;
    mock_backend.lists.lock().unwrap().push(ReminderListInfo {
        id: "list-a".to_string(),
        title: "SourceList".to_string(),
        color: String::new(),
    });
    mock_backend.lists.lock().unwrap().push(ReminderListInfo {
        id: "list-b".to_string(),
        title: "TargetList".to_string(),
        color: String::new(),
    });

    let sync = RemindersSyncService::new(mock_backend.clone());
    store
        .upsert_reminders_mapping(&RemindersProjectMapping {
            project_id: proj_a.id.clone(),
            reminder_list_id: "list-a".to_string(),
            reminder_list_name: "SourceList".to_string(),
            enabled: true,
            last_synced_at: None,
        })
        .unwrap();
    store
        .upsert_reminders_mapping(&RemindersProjectMapping {
            project_id: proj_b.id.clone(),
            reminder_list_id: "list-b".to_string(),
            reminder_list_name: "TargetList".to_string(),
            enabled: true,
            last_synced_at: None,
        })
        .unwrap();

    // Seed parent + subtask in Project A
    let mut parent = TodoTask::new("Move Me Across Projects");
    parent.project_id = Some(proj_a.id.clone());
    let parent = store.create_task(&parent).unwrap();

    let mut child = TodoTask::new("Child Subtask");
    child.project_id = Some(proj_a.id.clone());
    child.parent_task_id = Some(parent.id.clone());
    let child = store.create_task(&child).unwrap();

    // Initial sync pushes both tasks to List A
    let r1 = sync.sync_all(&hub);
    assert_eq!(r1.pushed_to_reminders, 2);
    assert_eq!(mock_backend.fetch_reminders("list-a").unwrap().len(), 2);
    assert_eq!(mock_backend.fetch_reminders("list-b").unwrap().len(), 0);

    // Move parent task from Project A -> Project B
    let mut moved_parent = store.get_task(&parent.id).unwrap().unwrap();
    moved_parent.project_id = Some(proj_b.id.clone());
    store.update_task(&moved_parent).unwrap();

    // Verify subtask cascaded to Project B and Project A now has 0 tasks
    assert_eq!(
        store.list_tasks(Some(&proj_a.id), false, None, true).unwrap().len(),
        0
    );
    assert_eq!(
        store.list_tasks(Some(&proj_b.id), false, None, true).unwrap().len(),
        2
    );
    assert_eq!(
        store.get_task(&child.id).unwrap().unwrap().project_id.as_deref(),
        Some(proj_b.id.as_str())
    );

    // Run full Reminders sync: List A must delete stale reminders and NEVER re-import duplicates into Project A!
    let r2 = sync.sync_all(&hub);
    assert!(r2.errors.is_empty(), "sync errors: {:?}", r2.errors);
    assert_eq!(
        store.list_tasks(Some(&proj_a.id), false, None, true).unwrap().len(),
        0,
        "Source project must stay at 0 tasks (no ghost re-import from Reminders)"
    );
    assert_eq!(
        store.list_tasks(Some(&proj_b.id), false, None, true).unwrap().len(),
        2,
        "Target project must have exactly the 2 moved tasks"
    );
    assert_eq!(
        mock_backend.fetch_reminders("list-a").unwrap().len(),
        0,
        "Stale reminders must be removed from source Reminders list"
    );
    assert_eq!(
        mock_backend.fetch_reminders("list-b").unwrap().len(),
        2,
        "Moved tasks must be pushed to target Reminders list"
    );
}

#[test]
fn windows_cross_platform_helpers_pipe_paths_and_hooks() {
    use tether_core::adapters::{expand_tilde, home_directory};

    // 1. Deterministic Windows Named Pipe naming (case- & slash-normalized)
    let p1 = SocketPathResolver::windows_pipe_name(r"C:\Users\Alice\AppData\Roaming\Tether\tether.sock");
    let p2 = SocketPathResolver::windows_pipe_name("c:/users/alice/appdata/roaming/tether/tether.sock");
    assert_eq!(p1, p2);
    assert!(p1.starts_with(r"\\.\pipe\tether-"));
    assert_eq!(
        SocketPathResolver::windows_pipe_name(r"\\.\pipe\custom-tether"),
        r"\\.\pipe\custom-tether"
    );

    // 2. USERPROFILE & HOMEDRIVE/HOMEPATH fallback + ~\ expansion
    let mut win_env = HashMap::new();
    win_env.insert("USERPROFILE".to_string(), r"C:\Users\Alice".to_string());
    assert_eq!(
        home_directory(&win_env).to_string_lossy(),
        r"C:\Users\Alice"
    );
    let expanded = expand_tilde(r"~\.codex\hooks.json", &win_env);
    assert!(expanded.contains("Alice") && expanded.ends_with(r".codex\hooks.json"));

    let mut drive_env = HashMap::new();
    drive_env.insert("HOMEDRIVE".to_string(), "D:".to_string());
    drive_env.insert("HOMEPATH".to_string(), r"\Users\Bob".to_string());
    assert_eq!(
        home_directory(&drive_env).to_string_lossy(),
        r"D:\Users\Bob"
    );

    // 3. Codex hook command matcher recognizes Windows paths & .exe suffix
    assert!(CodexHooksInstaller::is_tether_hook_command(
        r#""C:\Users\Alice\AppData\Local\Tether\tether.exe" hook --agent codex --event Stop"#
    ));
    assert!(CodexHooksInstaller::is_tether_hook_command(
        r"tether.exe hook --agent=codex --event SessionStart"
    ));
}
