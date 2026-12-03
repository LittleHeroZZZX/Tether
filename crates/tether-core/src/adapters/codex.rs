use crate::adapters::codex_hooks::{
    CodexHooksInstallResult, CodexHooksInstaller, CodexHooksInstallerError,
};
use crate::adapters::readonly_sqlite::{ReadOnlySqliteReader, SqliteCell};
use crate::adapters::types::*;
use crate::adapters::window_focuser::MacOsAppWindowController;
use crate::domain::*;
use crate::handoff::dispatcher::{DeepLinkUrlOpener, UrlOpener};
use async_trait::async_trait;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use url::Url;

pub struct CodexConfig {
    pub codex_home_directory: PathBuf,
    pub codex_executable_path: Option<String>,
    pub bundle_identifier: String,
    pub environment: HashMap<String, String>,
    pub url_opener: Arc<dyn UrlOpener>,
    pub process_runner: Arc<dyn ProcessRunning>,
    pub window_controller: Arc<dyn AppWindowControlling>,
    pub dispatch_startup_timeout_ms: u64,
}

impl Default for CodexConfig {
    fn default() -> Self {
        Self::from_env(std::env::vars().collect())
    }
}

impl CodexConfig {
    pub fn from_env(environment: HashMap<String, String>) -> Self {
        let codex_home_directory = if let Some(ch) = environment
            .get("CODEX_HOME")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(expand_tilde(ch, &environment))
        } else {
            home_directory(&environment).join(".codex")
        };
        let codex_executable_path = Self::resolve_default_codex_executable(&environment);
        Self {
            codex_home_directory,
            codex_executable_path,
            bundle_identifier: "com.openai.codex".to_string(),
            environment,
            url_opener: Arc::new(DeepLinkUrlOpener),
            process_runner: Arc::new(TokioProcessRunner),
            window_controller: Arc::new(MacOsAppWindowController::default()),
            dispatch_startup_timeout_ms: 2500,
        }
    }

    fn resolve_default_codex_executable(env: &HashMap<String, String>) -> Option<String> {
        let path_env = env.get("PATH").or_else(|| env.get("Path"));
        if let Some(path_env) = path_env {
            #[cfg(windows)]
            let names = ["codex.exe", "codex.cmd", "codex.bat", "codex"];
            #[cfg(not(windows))]
            let names = ["codex"];

            for dir in std::env::split_paths(path_env) {
                for name in names {
                    let cand = dir.join(name);
                    if is_executable_file(&cand) {
                        return Some(cand.to_string_lossy().to_string());
                    }
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let fallbacks = [
                "/opt/homebrew/bin/codex",
                "/usr/local/bin/codex",
                "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
            ];
            for p in fallbacks {
                if is_executable_file(Path::new(p)) {
                    return Some(p.to_string());
                }
            }
        }
        #[cfg(windows)]
        {
            let mut fallbacks: Vec<PathBuf> = Vec::new();
            if let Some(appdata) = env.get("APPDATA").filter(|s| !s.trim().is_empty()) {
                fallbacks.push(PathBuf::from(appdata).join("npm").join("codex.cmd"));
                fallbacks.push(PathBuf::from(appdata).join("npm").join("codex.exe"));
            }
            if let Some(local) = env.get("LOCALAPPDATA").filter(|s| !s.trim().is_empty()) {
                fallbacks.push(
                    PathBuf::from(local)
                        .join("Programs")
                        .join("Codex")
                        .join("codex.exe"),
                );
            }
            fallbacks.push(home_directory(env).join(".cargo").join("bin").join("codex.exe"));
            for p in &fallbacks {
                if is_executable_file(p) {
                    return Some(p.to_string_lossy().to_string());
                }
            }
        }
        None
    }
}

pub struct CodexAdapter {
    pub config: CodexConfig,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new(CodexConfig::default())
    }
}

impl CodexAdapter {
    pub fn new(config: CodexConfig) -> Self {
        Self { config }
    }

    pub fn install_hooks(
        &self,
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        now: Timestamp,
    ) -> Result<CodexHooksInstallResult, CodexHooksInstallerError> {
        let fallback_path = self
            .config
            .codex_home_directory
            .join("hooks.json")
            .to_string_lossy()
            .to_string();
        let resolved = hooks_path.unwrap_or(&fallback_path);
        CodexHooksInstaller::install_with_env(
            Some(resolved),
            tether_binary_path,
            now,
            &self.config.environment,
        )
    }

    pub fn extract_thread_id(json_line: &str) -> Option<String> {
        let obj = serde_json::from_str::<Value>(json_line).ok()?.as_object()?.clone();
        if obj.get("type").and_then(Value::as_str) == Some("thread.started") {
            if let Some(tid) = obj
                .get("thread_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(tid.to_string());
            }
        }
        first_non_empty(&[
            obj.get("thread_id").and_then(Value::as_str),
            obj.get("session_id").and_then(Value::as_str),
        ])
    }

    fn load_global_state(&self) -> GlobalStateSnapshot {
        let mut snap = GlobalStateSnapshot::default();
        let path = self.config.codex_home_directory.join(".codex-global-state.json");
        if !path.exists() {
            return snap;
        }
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) => {
                snap.warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Codex,
                    stage: ".codex-global-state.json".to_string(),
                    message: e.to_string(),
                });
                return snap;
            }
        };
        let root = match serde_json::from_slice::<Value>(&data) {
            Ok(Value::Object(m)) => m,
            Ok(_) => return snap,
            Err(e) => {
                snap.warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Codex,
                    stage: ".codex-global-state.json".to_string(),
                    message: e.to_string(),
                });
                return snap;
            }
        };

        if let Some(conns) = root
            .get("codex-managed-remote-connections")
            .and_then(Value::as_array)
        {
            for conn in conns {
                let Some(host_id) = conn.get("hostId").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let display = first_non_empty(&[
                    conn.get("alias").and_then(Value::as_str),
                    conn.get("hostname").and_then(Value::as_str),
                    conn.get("displayName").and_then(Value::as_str),
                    Some(host_id),
                ])
                .unwrap_or_else(|| host_id.to_string());
                snap.host_id_to_display_host
                    .insert(host_id.to_string(), display);
            }
        }

        if let Some(local_map) = root.get("local-projects").and_then(Value::as_object) {
            for (key, val) in local_map {
                let Some(proj) = val.as_object() else { continue };
                let id = proj
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(key)
                    .to_string();
                let name = proj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let roots = proj
                    .get("rootPaths")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                snap.local_projects.push(LocalProjectEntry {
                    id,
                    name,
                    root_paths: roots,
                });
            }
        }

        if let Some(remote_list) = root.get("remote-projects").and_then(Value::as_array) {
            for item in remote_list {
                let (Some(id), Some(host_id), Some(remote_path)) = (
                    item.get("id").and_then(Value::as_str),
                    item.get("hostId").and_then(Value::as_str),
                    item.get("remotePath").and_then(Value::as_str),
                ) else {
                    continue;
                };
                let entry = RemoteProjectEntry {
                    id: id.to_string(),
                    host_id: host_id.to_string(),
                    remote_path: remote_path.to_string(),
                    label: item.get("label").and_then(Value::as_str).map(str::to_string),
                };
                snap.remote_project_by_id
                    .insert(entry.id.clone(), entry.clone());
                snap.remote_projects.push(entry);
            }
        }

        if let Some(memberships) = root
            .get("thread-project-membership-host-ids")
            .and_then(Value::as_object)
        {
            for (tid, val) in memberships {
                if let Some(hid) = val.as_str() {
                    snap.thread_host_ids.insert(tid.clone(), hid.to_string());
                }
            }
        }

        if let Some(assignments) = root
            .get("thread-project-assignments")
            .and_then(Value::as_object)
        {
            for (tid, val) in assignments {
                let Some(dict) = val.as_object() else { continue };
                let kind = dict
                    .get("projectKind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let proj_id = dict
                    .get("projectId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let host_id = dict
                    .get("hostId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                snap.thread_assignments.insert(
                    tid.clone(),
                    ThreadProjectAssignment {
                        project_kind: kind,
                        project_id: proj_id,
                        host_id,
                    },
                );
            }
        }

        snap
    }

    fn load_session_index(&self) -> (HashMap<String, SessionIndexEntry>, Vec<AdapterDiscoveryWarning>) {
        let path = self.config.codex_home_directory.join("session_index.jsonl");
        if !path.exists() {
            return (HashMap::new(), Vec::new());
        }
        let Ok(raw) = fs::read(&path) else {
            return (
                HashMap::new(),
                vec![AdapterDiscoveryWarning {
                    agent_type: AgentType::Codex,
                    stage: "session_index.jsonl".to_string(),
                    message: "Unable to read session_index.jsonl".to_string(),
                }],
            );
        };

        let mut entries = HashMap::new();
        let mut malformed = 0usize;
        for slice in raw.split(|&b| b == b'\n') {
            if slice.is_empty() {
                continue;
            }
            let Ok(raw_line) = std::str::from_utf8(slice) else {
                malformed += 1;
                continue;
            };
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line) else {
                malformed += 1;
                continue;
            };
            let Some(id) = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                malformed += 1;
                continue;
            };
            let thread_name = obj
                .get("thread_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let updated_at = obj
                .get("updated_at")
                .and_then(Value::as_str)
                .and_then(TetherTime::parse_iso8601);
            entries.insert(
                id.to_string(),
                SessionIndexEntry {
                    thread_name,
                    updated_at,
                },
            );
        }

        let mut warnings = Vec::new();
        if malformed > 0 {
            warnings.push(AdapterDiscoveryWarning {
                agent_type: AgentType::Codex,
                stage: "session_index.jsonl".to_string(),
                message: format!("Skipped {malformed} malformed line(s) in session_index.jsonl"),
            });
        }
        (entries, warnings)
    }
}

#[async_trait]
impl AgentAdapter for CodexAdapter {
    fn agent_type(&self) -> AgentType {
        AgentType::Codex
    }

    async fn discover_targets(&self) -> (Vec<DiscoveredTarget>, Vec<AdapterDiscoveryWarning>) {
        let mut targets = Vec::new();
        let mut warnings = Vec::new();

        let gs = self.load_global_state();
        warnings.extend(gs.warnings);

        for lp in &gs.local_projects {
            for root in &lp.root_paths {
                let path = root.trim();
                if path.is_empty() {
                    continue;
                }
                let name = if lp.name.is_empty() {
                    basename(path)
                } else {
                    lp.name.clone()
                };
                targets.push(DiscoveredTarget {
                    agent_type: AgentType::Codex,
                    project_name: name.clone(),
                    label: name,
                    environment_mode: EnvironmentMode::Local,
                    ssh_host: None,
                    agent_project_id: Some(lp.id.clone()),
                    environment_id: None,
                    workspace_path: path.to_string(),
                });
            }
        }

        for rp in &gs.remote_projects {
            let ssh_host = gs
                .host_id_to_display_host
                .get(&rp.host_id)
                .cloned()
                .unwrap_or_else(|| strip_remote_prefix(&rp.host_id));
            let path = rp.remote_path.trim().to_string();
            let name = rp
                .label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| basename(&path));
            targets.push(DiscoveredTarget {
                agent_type: AgentType::Codex,
                project_name: name.clone(),
                label: format!("{name} (SSH: {ssh_host})"),
                environment_mode: EnvironmentMode::ClientSsh,
                ssh_host: Some(ssh_host),
                agent_project_id: Some(rp.id.clone()),
                environment_id: Some(rp.host_id.clone()),
                workspace_path: path,
            });
        }

        // 2. state_5.sqlite
        let db_path = self.config.codex_home_directory.join("state_5.sqlite");
        let reader = ReadOnlySqliteReader::new(db_path.to_string_lossy().to_string());
        if reader.exists() {
            let res = (|| -> Result<(), String> {
                if reader.table_exists("projects")? && reader.table_exists("project_roots")? {
                    let rows = reader.query(
                        "SELECT p.id, p.name, r.path
                         FROM projects p
                         LEFT JOIN project_roots r ON r.project_id = p.id
                         ORDER BY p.position ASC, r.position ASC;",
                        &[],
                    )?;
                    for row in rows {
                        let Some(pid) = row.first().and_then(SqliteCell::as_opt_string).filter(|s| !s.is_empty()) else {
                            continue;
                        };
                        let raw_name = row.get(1).and_then(SqliteCell::as_opt_string).unwrap_or_default();
                        let root_path = row
                            .get(2)
                            .and_then(SqliteCell::as_opt_string)
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        if root_path.is_empty() {
                            continue;
                        }
                        let name = if raw_name.is_empty() {
                            basename(&root_path)
                        } else {
                            raw_name
                        };
                        targets.push(DiscoveredTarget {
                            agent_type: AgentType::Codex,
                            project_name: name.clone(),
                            label: name,
                            environment_mode: EnvironmentMode::Local,
                            ssh_host: None,
                            agent_project_id: Some(pid),
                            environment_id: None,
                            workspace_path: root_path,
                        });
                    }
                }
                Ok(())
            })();
            if let Err(msg) = res {
                warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Codex,
                    stage: "state_5.sqlite/projects".to_string(),
                    message: msg,
                });
            }
        }

        (deduplicate_codex_targets(targets), warnings)
    }

    async fn discover_wild_sessions(&self) -> (Vec<WildSession>, Vec<AdapterDiscoveryWarning>) {
        let mut warnings = Vec::new();
        let gs = self.load_global_state();
        warnings.extend(gs.warnings.clone());

        let (index_entries, index_warnings) = self.load_session_index();
        warnings.extend(index_warnings);

        let mut by_thread_id: HashMap<String, WildSession> = HashMap::new();
        let mut archived_or_subagent: HashSet<String> = HashSet::new();

        let db_path = self.config.codex_home_directory.join("state_5.sqlite");
        let reader = ReadOnlySqliteReader::new(db_path.to_string_lossy().to_string());
        if reader.exists() {
            let res = (|| -> Result<(), String> {
                if !reader.table_exists("threads")? {
                    return Ok(());
                }
                let cols = reader.table_columns("threads")?;
                let mut spawn_child_ids = HashSet::new();
                if reader.table_exists("thread_spawn_edges")? {
                    for r in reader.query("SELECT child_thread_id FROM thread_spawn_edges;", &[])? {
                        if let Some(cid) = r.first().and_then(SqliteCell::as_opt_string).filter(|s| !s.is_empty()) {
                            spawn_child_ids.insert(cid.clone());
                            archived_or_subagent.insert(cid);
                        }
                    }
                }
                if cols.contains("archived") {
                    for r in reader.query("SELECT id FROM threads WHERE archived != 0;", &[])? {
                        if let Some(aid) = r.first().and_then(SqliteCell::as_opt_string).filter(|s| !s.is_empty()) {
                            archived_or_subagent.insert(aid);
                        }
                    }
                }
                if cols.contains("source") {
                    for r in reader.query(
                        "SELECT id, source FROM threads WHERE LOWER(source) LIKE '%subagent%';",
                        &[],
                    )? {
                        if let (Some(sid), Some(src)) = (
                            r.first().and_then(SqliteCell::as_opt_string).filter(|s| !s.is_empty()),
                            r.get(1).and_then(SqliteCell::as_opt_string),
                        ) {
                            if is_subagent_source(&src) {
                                archived_or_subagent.insert(sid);
                            }
                        }
                    }
                }

                let select_cols = [
                    "id",
                    if cols.contains("cwd") { "cwd" } else { "''" },
                    if cols.contains("title") { "title" } else { "''" },
                    if cols.contains("name") { "name" } else { "NULL" },
                    if cols.contains("preview") { "preview" } else { "NULL" },
                    if cols.contains("first_user_message") { "first_user_message" } else { "NULL" },
                    if cols.contains("source") { "source" } else { "''" },
                    if cols.contains("project_id") { "project_id" } else { "NULL" },
                    if cols.contains("updated_at") { "updated_at" } else { "0" },
                    if cols.contains("updated_at_ms") { "updated_at_ms" } else { "NULL" },
                    if cols.contains("recency_at_ms") { "recency_at_ms" } else { "NULL" },
                ]
                .join(", ");

                let where_clause = if cols.contains("archived") {
                    "WHERE COALESCE(archived, 0) = 0"
                } else {
                    ""
                };
                let order_expr = if cols.contains("recency_at_ms") && cols.contains("updated_at_ms") {
                    "COALESCE(recency_at_ms, updated_at_ms, updated_at * 1000) DESC"
                } else if cols.contains("updated_at_ms") {
                    "COALESCE(updated_at_ms, updated_at * 1000) DESC"
                } else if cols.contains("updated_at") {
                    "updated_at DESC"
                } else {
                    "rowid DESC"
                };

                let sql = format!("SELECT {select_cols} FROM threads {where_clause} ORDER BY {order_expr} LIMIT 200;");
                for row in reader.query(&sql, &[])? {
                    let Some(thread_id) = row.first().and_then(SqliteCell::as_opt_string).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let source_val = row.get(6).and_then(SqliteCell::as_opt_string).unwrap_or_default();
                    if spawn_child_ids.contains(&thread_id) || is_subagent_source(&source_val) {
                        archived_or_subagent.insert(thread_id);
                        continue;
                    }

                    let cwd = row.get(1).and_then(SqliteCell::as_opt_string).unwrap_or_default().trim().to_string();
                    let title = row.get(2).and_then(SqliteCell::as_opt_string).unwrap_or_default().trim().to_string();
                    let name = row.get(3).and_then(SqliteCell::as_opt_string).unwrap_or_default().trim().to_string();
                    let preview = row.get(4).and_then(SqliteCell::as_opt_string).unwrap_or_default().trim().to_string();
                    let first_msg = row.get(5).and_then(SqliteCell::as_opt_string).unwrap_or_default().trim().to_string();
                    let project_id = row.get(7).and_then(SqliteCell::as_opt_string).unwrap_or_default().trim().to_string();
                    let updated_sec = row.get(8).and_then(SqliteCell::as_opt_i64).unwrap_or(0);
                    let updated_ms = row.get(9).and_then(SqliteCell::as_opt_i64);
                    let recency_ms = row.get(10).and_then(SqliteCell::as_opt_i64);

                    let effective_ms = recency_ms
                        .or(updated_ms)
                        .or_else(|| (updated_sec > 0).then_some(updated_sec * 1000));
                    let index_entry = index_entries.get(&thread_id);
                    let last_active = effective_ms
                        .map(TetherTime::from_millis)
                        .or_else(|| index_entry.and_then(|e| e.updated_at))
                        .unwrap_or_else(TetherTime::now);

                    let cwd_base = (!cwd.is_empty()).then(|| basename(&cwd));
                    let resolved_title = first_non_empty(&[
                        index_entry.map(|e| e.thread_name.as_str()),
                        Some(name.as_str()),
                        Some(title.as_str()),
                        Some(first_msg.as_str()),
                        cwd_base.as_deref(),
                        Some(thread_id.as_str()),
                    ])
                    .unwrap_or_else(|| thread_id.clone());

                    let assignment = gs.thread_assignments.get(&thread_id);
                    let eff_project_id = if project_id.is_empty() {
                        assignment.and_then(|a| a.project_id.clone())
                    } else {
                        Some(project_id)
                    };
                    let (mode, ssh_host, host_id) =
                        resolve_remote_info(&thread_id, eff_project_id.as_deref(), &gs);

                    by_thread_id.insert(
                        thread_id.clone(),
                        WildSession {
                            id: format!("codex:{thread_id}"),
                            agent_type: AgentType::Codex,
                            external_session_id: thread_id,
                            title: resolved_title,
                            state: SessionState::TurnDone,
                            environment_mode: mode,
                            ssh_host,
                            workspace_path: (!cwd.is_empty()).then_some(cwd),
                            agent_project_id: eff_project_id,
                            environment_id: host_id,
                            last_hint: if preview.is_empty() { title } else { preview },
                            last_active_at: last_active,
                            source: "state_5.sqlite".to_string(),
                        },
                    );
                }
                Ok(())
            })();

            if let Err(msg) = res {
                warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Codex,
                    stage: "state_5.sqlite/threads".to_string(),
                    message: msg,
                });
            }
        }

        // Supplement with session_index.jsonl
        for (thread_id, entry) in index_entries {
            if archived_or_subagent.contains(&thread_id) || by_thread_id.contains_key(&thread_id) {
                continue;
            }
            let assignment = gs.thread_assignments.get(&thread_id);
            let eff_pid = assignment.and_then(|a| a.project_id.clone());
            let (mode, ssh_host, host_id) = resolve_remote_info(&thread_id, eff_pid.as_deref(), &gs);
            let title = if entry.thread_name.is_empty() {
                thread_id.clone()
            } else {
                entry.thread_name.clone()
            };
            by_thread_id.insert(
                thread_id.clone(),
                WildSession {
                    id: format!("codex:{thread_id}"),
                    agent_type: AgentType::Codex,
                    external_session_id: thread_id,
                    title,
                    state: SessionState::TurnDone,
                    environment_mode: mode,
                    ssh_host,
                    workspace_path: None,
                    agent_project_id: eff_pid,
                    environment_id: host_id,
                    last_hint: entry.thread_name,
                    last_active_at: entry.updated_at.unwrap_or_else(TetherTime::now),
                    source: "session_index.jsonl".to_string(),
                },
            );
        }

        let mut sorted: Vec<WildSession> = by_thread_id.into_values().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.last_active_at));
        (sorted, warnings)
    }

    async fn dispatch_session(
        &self,
        request: &SessionDispatchRequest,
    ) -> Result<SessionDispatchResult, AdapterError> {
        let target = &request.target;

        if target.environment_mode == EnvironmentMode::ClientSsh {
            let mut url = Url::parse("codex://threads/new").expect("valid codex url");
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("prompt", &request.prompt);
                if !target.workspace_path.is_empty() {
                    pairs.append_pair("path", &target.workspace_path);
                }
                if let Some(host_id) = target.environment_id.as_deref().filter(|s| !s.is_empty()) {
                    pairs.append_pair("hostId", host_id);
                }
                if let Some(pid) = target.agent_project_id.as_deref().filter(|s| !s.is_empty()) {
                    pairs.append_pair("projectId", pid);
                }
            }
            if !self.config.url_opener.open(url.as_str()).await {
                return Err(AdapterError::ClientUnavailable(
                    AgentType::Codex,
                    "Unable to open Codex Desktop deep link for client_ssh target".to_string(),
                ));
            }
            return Ok(SessionDispatchResult {
                external_session_id: format!("codex-pending-{}", new_uuid()),
                initial_state: SessionState::Queued,
                hint: "Dispatched via Codex Desktop remote deep link".to_string(),
                environment_mode: EnvironmentMode::ClientSsh,
                ssh_host: target.ssh_host.clone(),
                workspace_path: (!target.workspace_path.is_empty())
                    .then(|| target.workspace_path.clone()),
            });
        }

        let Some(codex_exe) = self
            .config
            .codex_executable_path
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            return Err(AdapterError::ClientUnavailable(
                AgentType::Codex,
                "Codex CLI executable not found in PATH or standard locations".to_string(),
            ));
        };

        let mut args = vec!["exec".to_string()];
        let workspace = target.workspace_path.trim();
        if !workspace.is_empty() {
            args.push("-C".to_string());
            args.push(workspace.to_string());
        }
        args.push("--json".to_string());
        args.push("--".to_string());
        args.push(request.prompt.clone());

        let spawn_result = self
            .config
            .process_runner
            .spawn_and_read_line(
                codex_exe,
                &args,
                &self.config.environment,
                (!workspace.is_empty()).then_some(workspace),
                self.config.dispatch_startup_timeout_ms,
                Box::new(|line| Self::extract_thread_id(line).is_some()),
            )
            .await
            .map_err(|e| AdapterError::ProcessFailed {
                agent: AgentType::Codex,
                command: format!("{codex_exe} {}", args.join(" ")),
                exit_code: -1,
                stderr: e,
            })?;

        if let Some(line) = spawn_result.matched_line {
            if let Some(thread_id) = Self::extract_thread_id(&line) {
                return Ok(SessionDispatchResult {
                    external_session_id: thread_id,
                    initial_state: SessionState::Running,
                    hint: "Dispatched via Codex CLI".to_string(),
                    environment_mode: EnvironmentMode::Local,
                    ssh_host: None,
                    workspace_path: (!workspace.is_empty()).then(|| workspace.to_string()),
                });
            }
        }

        if let Some(code) = spawn_result.exited_with_code {
            return Err(AdapterError::ProcessFailed {
                agent: AgentType::Codex,
                command: format!("{codex_exe} {}", args.join(" ")),
                exit_code: code,
                stderr: "codex exec exited before emitting thread.started".to_string(),
            });
        }

        Ok(SessionDispatchResult {
            external_session_id: format!("codex-pid-{}", spawn_result.pid),
            initial_state: SessionState::Queued,
            hint: format!("Codex session starting (pid {})", spawn_result.pid),
            environment_mode: EnvironmentMode::Local,
            ssh_host: None,
            workspace_path: (!workspace.is_empty()).then(|| workspace.to_string()),
        })
    }

    async fn focus_session(&self, session: &AgentSession, target: Option<&WorkspaceTarget>) -> bool {
        let effective_mode = session
            .environment_mode
            .or_else(|| target.map(|t| t.environment_mode))
            .unwrap_or(EnvironmentMode::Local);
        let effective_host = session
            .ssh_host
            .as_deref()
            .or_else(|| target.and_then(|t| t.ssh_host.as_deref()));
        let effective_path = session
            .workspace_path
            .as_deref()
            .or_else(|| target.map(|t| t.workspace_path.as_str()));

        let mut effective_host_id = target
            .and_then(|t| t.environment_id.as_deref())
            .or(session.environment_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if effective_mode == EnvironmentMode::ClientSsh && effective_host_id.is_none() {
            let gs = self.load_global_state();
            if let Some(mapped) = gs.thread_host_ids.get(&session.external_session_id).filter(|s| !s.is_empty()) {
                effective_host_id = Some(mapped.clone());
            } else if let Some(ah) = gs
                .thread_assignments
                .get(&session.external_session_id)
                .and_then(|a| a.host_id.as_ref())
                .filter(|s| !s.is_empty())
            {
                effective_host_id = Some(ah.clone());
            } else if let Some(apid) = gs
                .thread_assignments
                .get(&session.external_session_id)
                .and_then(|a| a.project_id.as_deref())
            {
                if let Some(rp) = gs.remote_project_by_id.get(apid) {
                    effective_host_id = Some(rp.host_id.clone());
                }
            } else if let Some(path) = effective_path.map(str::trim).filter(|s| !s.is_empty()) {
                if let Some(rp) = gs.remote_projects.iter().find(|p| p.remote_path.trim() == path) {
                    effective_host_id = Some(rp.host_id.clone());
                }
            }

            if effective_host_id.is_none() {
                if let Some(host) = effective_host.map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some((k, _)) = gs
                        .host_id_to_display_host
                        .iter()
                        .find(|(k, v)| v.as_str() == host || strip_remote_prefix(k) == host)
                    {
                        effective_host_id = Some(k.clone());
                    } else if let Some(rp) = gs
                        .remote_projects
                        .iter()
                        .find(|p| strip_remote_prefix(&p.host_id) == host)
                    {
                        effective_host_id = Some(rp.host_id.clone());
                    }
                }
            }
        }

        let name_hints = vec!["Codex".to_string(), "ChatGPT".to_string()];

        // 1. Open codex://threads/<id> deep link
        if !session.external_session_id.is_empty()
            && !session.external_session_id.starts_with("codex-pending-")
            && !session.external_session_id.starts_with("codex-pid-")
        {
            if let Ok(mut url) = Url::parse(&format!("codex://threads/{}", session.external_session_id)) {
                if effective_mode == EnvironmentMode::ClientSsh {
                    if let Some(hid) =
                        first_non_empty(&[effective_host_id.as_deref(), effective_host])
                    {
                        url.query_pairs_mut().append_pair("hostId", &hid);
                    }
                }
                if self.config.url_opener.open(url.as_str()).await {
                    let _ = self
                        .config
                        .window_controller
                        .activate_application(Some(&self.config.bundle_identifier), &name_hints)
                        .await;
                    return true;
                }
            }
        }

        // 2. Fallback: activate Codex/ChatGPT app & AX/AppleScript window-title raise
        let mut candidates = Vec::new();
        if let Some(path) = effective_path.filter(|s| !s.is_empty()) {
            let base = basename(path);
            if !base.is_empty() {
                candidates.push(base);
            }
        }
        if let Some(host) = effective_host.filter(|s| !s.is_empty()) {
            candidates.push(host.to_string());
        }
        if !session.label.is_empty() {
            candidates.push(session.label.clone());
        }
        if let Some(tl) = target.map(|t| t.label.as_str()).filter(|s| !s.is_empty()) {
            candidates.push(tl.to_string());
        }
        candidates.push("Codex".to_string());
        candidates.push("ChatGPT".to_string());

        self.config
            .window_controller
            .raise_window(
                Some(&self.config.bundle_identifier),
                &name_hints,
                &candidates,
            )
            .await
    }
}

#[derive(Debug, Clone)]
struct LocalProjectEntry {
    id: String,
    name: String,
    root_paths: Vec<String>,
}

#[derive(Debug, Clone)]
struct RemoteProjectEntry {
    id: String,
    host_id: String,
    remote_path: String,
    label: Option<String>,
}

#[derive(Debug, Clone)]
struct ThreadProjectAssignment {
    project_kind: String,
    project_id: Option<String>,
    host_id: Option<String>,
}

#[derive(Debug, Default)]
struct GlobalStateSnapshot {
    local_projects: Vec<LocalProjectEntry>,
    remote_projects: Vec<RemoteProjectEntry>,
    host_id_to_display_host: HashMap<String, String>,
    thread_host_ids: HashMap<String, String>,
    thread_assignments: HashMap<String, ThreadProjectAssignment>,
    remote_project_by_id: HashMap<String, RemoteProjectEntry>,
    warnings: Vec<AdapterDiscoveryWarning>,
}

struct SessionIndexEntry {
    thread_name: String,
    updated_at: Option<Timestamp>,
}

fn resolve_remote_info(
    thread_id: &str,
    project_id: Option<&str>,
    gs: &GlobalStateSnapshot,
) -> (EnvironmentMode, Option<String>, Option<String>) {
    if let Some(host_id) = gs.thread_host_ids.get(thread_id).filter(|s| !s.is_empty()) {
        let ssh_host = gs
            .host_id_to_display_host
            .get(host_id)
            .cloned()
            .unwrap_or_else(|| strip_remote_prefix(host_id));
        return (EnvironmentMode::ClientSsh, Some(ssh_host), Some(host_id.clone()));
    }
    if let Some(assignment) = gs.thread_assignments.get(thread_id) {
        if let Some(host_id) = assignment.host_id.as_deref().filter(|s| !s.is_empty()) {
            let ssh_host = gs
                .host_id_to_display_host
                .get(host_id)
                .cloned()
                .unwrap_or_else(|| strip_remote_prefix(host_id));
            return (
                EnvironmentMode::ClientSsh,
                Some(ssh_host),
                Some(host_id.to_string()),
            );
        }
        if let Some(pid) = assignment.project_id.as_deref().or(project_id) {
            if let Some(rp) = gs.remote_project_by_id.get(pid) {
                let ssh_host = gs
                    .host_id_to_display_host
                    .get(&rp.host_id)
                    .cloned()
                    .unwrap_or_else(|| strip_remote_prefix(&rp.host_id));
                return (
                    EnvironmentMode::ClientSsh,
                    Some(ssh_host),
                    Some(rp.host_id.clone()),
                );
            }
        }
        if assignment.project_kind.eq_ignore_ascii_case("remote") {
            return (EnvironmentMode::ClientSsh, None, None);
        }
    }
    if let Some(pid) = project_id {
        if let Some(rp) = gs.remote_project_by_id.get(pid) {
            let ssh_host = gs
                .host_id_to_display_host
                .get(&rp.host_id)
                .cloned()
                .unwrap_or_else(|| strip_remote_prefix(&rp.host_id));
            return (
                EnvironmentMode::ClientSsh,
                Some(ssh_host),
                Some(rp.host_id.clone()),
            );
        }
    }
    (EnvironmentMode::Local, None, None)
}

fn strip_remote_prefix(host_id: &str) -> String {
    for prefix in [
        "remote-ssh-discovered:",
        "remote-ssh-codex-managed:",
        "remote-control:",
    ] {
        if let Some(stripped) = host_id.strip_prefix(prefix) {
            if !stripped.is_empty() {
                return stripped.to_string();
            }
        }
    }
    host_id.to_string()
}

fn is_subagent_source(source: &str) -> bool {
    let lower = source.trim().to_ascii_lowercase();
    lower == "subagent" || lower.starts_with("subagent:") || lower.contains("\"subagent\"")
}

fn basename(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn first_non_empty(candidates: &[Option<&str>]) -> Option<String> {
    candidates
        .iter()
        .flatten()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

fn deduplicate_codex_targets(targets: Vec<DiscoveredTarget>) -> Vec<DiscoveredTarget> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for t in targets {
        let norm_path = t.workspace_path.trim();
        let host = t.ssh_host.as_deref().unwrap_or("").to_ascii_lowercase();
        let key = format!(
            "{}|{}|{}|{}",
            t.agent_type.as_str(),
            t.environment_mode.as_str(),
            host,
            norm_path
        );
        if seen.insert(key) {
            out.push(t);
        }
    }
    out
}
