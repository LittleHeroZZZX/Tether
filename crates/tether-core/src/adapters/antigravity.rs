use crate::adapters::readonly_sqlite::{ReadOnlySqliteReader, SqliteCell};
use crate::adapters::types::*;
use crate::adapters::window_focuser::MacOsAppWindowController;
use crate::domain::*;
use crate::handoff::dispatcher::{DeepLinkUrlOpener, UrlOpener};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use url::Url;

pub struct AntigravityConfig {
    pub daemon_directory: PathBuf,
    pub summaries_database_path: String,
    pub app_support_directory: PathBuf,
    pub antigravity_app_executable_path: String,
    pub bundle_identifier: String,
    pub environment: HashMap<String, String>,
    pub pid_is_alive: Arc<dyn Fn(i32) -> bool + Send + Sync>,
    pub http_transport: Arc<dyn HttpTransport>,
    pub url_opener: Arc<dyn UrlOpener>,
    pub process_runner: Arc<dyn ProcessRunning>,
    pub window_controller: Arc<dyn AppWindowControlling>,
}

impl Default for AntigravityConfig {
    fn default() -> Self {
        Self::from_env(std::env::vars().collect())
    }
}

impl AntigravityConfig {
    pub fn from_env(environment: HashMap<String, String>) -> Self {
        let home = home_directory(&environment);
        let gemini_base = home.join(".gemini").join("antigravity");
        let app_support_directory = default_antigravity_app_support_dir(&environment);
        let antigravity_app_executable_path = Self::resolve_default_app_executable(&environment);
        Self {
            daemon_directory: gemini_base.join("daemon"),
            summaries_database_path: gemini_base
                .join("conversation_summaries.db")
                .to_string_lossy()
                .to_string(),
            app_support_directory,
            antigravity_app_executable_path,
            bundle_identifier: "com.google.antigravity".to_string(),
            environment,
            pid_is_alive: Arc::new(is_pid_alive),
            http_transport: Arc::new(ReqwestHttpTransport::default()),
            url_opener: Arc::new(DeepLinkUrlOpener),
            process_runner: Arc::new(TokioProcessRunner),
            window_controller: Arc::new(MacOsAppWindowController::default()),
        }
    }

    fn resolve_default_app_executable(env: &HashMap<String, String>) -> String {
        #[cfg(target_os = "macos")]
        {
            let _ = env;
            let candidates = [
                "/Applications/Antigravity.app/Contents/MacOS/Antigravity",
                "/Applications/Antigravity 中文.app/Contents/MacOS/Antigravity",
            ];
            for path in candidates {
                if is_executable_file(Path::new(path)) {
                    return path.to_string();
                }
            }
            candidates[0].to_string()
        }
        #[cfg(windows)]
        {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Some(local) = env
                .get("LOCALAPPDATA")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                candidates.push(
                    PathBuf::from(local)
                        .join("Programs")
                        .join("Antigravity")
                        .join("Antigravity.exe"),
                );
                candidates.push(
                    PathBuf::from(local)
                        .join("Antigravity")
                        .join("Antigravity.exe"),
                );
            }
            if let Some(pf) = env
                .get("ProgramFiles")
                .or_else(|| env.get("PROGRAMFILES"))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                candidates.push(
                    PathBuf::from(pf)
                        .join("Antigravity")
                        .join("Antigravity.exe"),
                );
            }
            if let Some(path_env) = env.get("PATH").or_else(|| env.get("Path")) {
                for dir in std::env::split_paths(path_env) {
                    candidates.push(dir.join("Antigravity.exe"));
                    candidates.push(dir.join("antigravity.exe"));
                }
            }
            for cand in &candidates {
                if is_executable_file(cand) {
                    return cand.to_string_lossy().to_string();
                }
            }
            "Antigravity.exe".to_string()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = env;
            "antigravity".to_string()
        }
    }
}

fn is_pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
            if handle.is_null() {
                // ERROR_ACCESS_DENIED (5) means the process exists with higher privilege
                return std::io::Error::last_os_error().raw_os_error() == Some(5);
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            CloseHandle(handle);
            ok != 0 && exit_code == STILL_ACTIVE as u32
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntigravityHost {
    Local,
    Ssh(String),
}

impl AntigravityHost {
    pub fn environment_mode(&self) -> EnvironmentMode {
        match self {
            Self::Local => EnvironmentMode::Local,
            Self::Ssh(_) => EnvironmentMode::ClientSsh,
        }
    }

    pub fn ssh_host(&self) -> Option<&str> {
        match self {
            Self::Local => None,
            Self::Ssh(h) => Some(h.as_str()),
        }
    }

    pub fn rpc_source(&self) -> String {
        match self {
            Self::Local => "ls_rpc".to_string(),
            Self::Ssh(h) => format!("ssh_rpc:{h}"),
        }
    }

    pub fn db_source(&self) -> String {
        match self {
            Self::Local => "conversation_summaries".to_string(),
            Self::Ssh(h) => format!("ssh_db:{h}"),
        }
    }
}

pub fn ssh_control_socket_path(host: &str) -> PathBuf {
    // FNV-1a 64-bit hash keeps macOS Unix socket path well under the 104-byte sun_path limit
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in host.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    #[cfg(unix)]
    {
        PathBuf::from(format!("/tmp/tether-ssh-{hash:016x}.ctl"))
    }
    #[cfg(windows)]
    {
        std::env::temp_dir().join(format!("tether-ssh-{hash:016x}.ctl"))
    }
}

pub fn ssh_multiplex_args(host: &str, connect_timeout_secs: u64, use_control_master: bool) -> Vec<String> {
    let mut args = vec![
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        format!("ConnectTimeout={connect_timeout_secs}"),
        "-o".to_string(),
        "ServerAliveInterval=15".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
    ];
    #[cfg(not(windows))]
    if use_control_master {
        let ctl = ssh_control_socket_path(host);
        args.push("-o".to_string());
        args.push("ControlMaster=auto".to_string());
        args.push("-o".to_string());
        args.push("ControlPersist=120".to_string());
        args.push("-o".to_string());
        args.push(format!("ControlPath={}", ctl.display()));
    }
    #[cfg(windows)]
    let _ = (host, use_control_master);
    args
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubEndpoint {
    pub pid: i32,
    #[serde(default)]
    pub http_port: Option<u16>,
    #[serde(default)]
    pub https_port: Option<u16>,
    #[serde(default)]
    pub ls_version: Option<String>,
    pub csrf_token: String,
}

pub struct AntigravityAdapter {
    pub config: AntigravityConfig,
}

impl Default for AntigravityAdapter {
    fn default() -> Self {
        Self::new(AntigravityConfig::default())
    }
}

impl AntigravityAdapter {
    pub fn new(config: AntigravityConfig) -> Self {
        Self { config }
    }

    pub fn discover_configured_ssh_hosts(&self) -> Vec<String> {
        let (_, ssh_hosts, _) = self.read_app_storage_targets();
        ssh_hosts
    }

    /// Execute an SSH command using ControlMaster multiplexing with automatic stale-socket
    /// recovery: if SSH exits with 255 (e.g. after macOS sleep/wake or network switch),
    /// remove the stale control socket and retry once cleanly.
    async fn run_ssh_with_recovery(
        &self,
        host: &str,
        remote_command: String,
        connect_timeout_secs: u64,
        exec_timeout_ms: u64,
    ) -> Result<ProcessOutput, String> {
        let ssh_bin = ssh_executable_path();
        #[cfg(windows)]
        let use_cm = false;
        #[cfg(not(windows))]
        let use_cm = self.config.process_runner.is_production_runner();
        let build_args = |cm: bool| {
            let mut args = ssh_multiplex_args(host, connect_timeout_secs, cm);
            args.push(host.to_string());
            args.push(remote_command.clone());
            args
        };

        let first = self
            .config
            .process_runner
            .run(
                &ssh_bin,
                &build_args(use_cm),
                &self.config.environment,
                None,
                exec_timeout_ms,
            )
            .await?;

        if use_cm && first.exit_code == 255 {
            let ctl = ssh_control_socket_path(host);
            if ctl.exists() {
                let _ = fs::remove_file(&ctl);
            }
            return self
                .config
                .process_runner
                .run(
                    &ssh_bin,
                    &build_args(true),
                    &self.config.environment,
                    None,
                    exec_timeout_ms,
                )
                .await;
        }
        Ok(first)
    }

    /// Unified trajectory summary parser shared identically by Local and SSH Antigravity hosts.
    fn parse_trajectory_summaries_for_host(
        host: &AntigravityHost,
        summaries: &Map<String, Value>,
        by_ext_id: &mut HashMap<String, WildSession>,
    ) {
        for (conv_id, summary_val) in summaries {
            let Some(obj) = summary_val.as_object() else { continue };
            if is_subtrajectory(obj) {
                continue;
            }
            // CRITICAL: Map key `conversationId` is canonical `/c/<id>`, NOT internal `trajectoryId`.
            let id = first_non_empty(&[
                Some(conv_id.as_str()),
                obj.get("cascadeId").and_then(Value::as_str),
                obj.get("trajectoryId").and_then(Value::as_str),
            ]);
            let Some(id) = id else { continue };

            let killed = obj.get("killed").and_then(Value::as_bool).unwrap_or(false);
            let status_str = obj.get("status").and_then(Value::as_str).unwrap_or("");
            let has_waiting = obj
                .get("waitingSteps")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            let mapped_state = map_cascade_status(status_str, killed, has_waiting);

            let ws_uri = extract_workspace_uri(obj);
            let parsed_ws = ws_uri.as_deref().and_then(Self::parse_workspace_uri);

            let last_modified = obj
                .get("lastModifiedTime")
                .and_then(Value::as_str)
                .and_then(TetherTime::parse_iso8601)
                .unwrap_or_else(TetherTime::now);
            let meta = obj.get("trajectoryMetadata").and_then(Value::as_object);
            let project_id = meta
                .and_then(|m| m.get("projectId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let env_id = match host {
                AntigravityHost::Ssh(h) => Some(h.clone()),
                AntigravityHost::Local => first_non_empty(&[
                    obj.get("environmentId").and_then(Value::as_str),
                    meta.and_then(|m| m.get("environmentId")).and_then(Value::as_str),
                ]),
            };
            let ws_path = parsed_ws.as_ref().map(|w| w.2.clone());
            let title = first_non_empty(&[
                obj.get("title").and_then(Value::as_str),
                obj.get("summary").and_then(Value::as_str),
            ])
            .or_else(|| ws_path.as_deref().map(|p| project_name_from_path(p, "Antigravity")))
            .unwrap_or_else(|| "Antigravity Session".to_string());
            let reason = sanitize_session_hint(
                obj.get("latestExecutorTerminationReason")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );

            let (env_mode, ssh_host) = match host {
                AntigravityHost::Ssh(h) => (EnvironmentMode::ClientSsh, Some(h.clone())),
                AntigravityHost::Local => (
                    parsed_ws
                        .as_ref()
                        .map(|w| w.0)
                        .unwrap_or(EnvironmentMode::Local),
                    parsed_ws.as_ref().and_then(|w| w.1.clone()),
                ),
            };

            by_ext_id.insert(
                id.clone(),
                WildSession {
                    id: format!("antigravity:{id}"),
                    agent_type: AgentType::Antigravity,
                    external_session_id: id,
                    title,
                    state: mapped_state,
                    environment_mode: env_mode,
                    ssh_host,
                    workspace_path: ws_path,
                    agent_project_id: project_id,
                    environment_id: env_id,
                    last_hint: reason,
                    last_active_at: last_modified,
                    source: host.rpc_source(),
                },
            );
        }
    }

    pub fn discover_live_hubs(&self) -> Vec<HubEndpoint> {
        let Ok(entries) = fs::read_dir(&self.config.daemon_directory) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

        let mut hubs = Vec::new();
        for path in paths {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("hub_") || path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(data) = fs::read(&path) else {
                continue;
            };
            let Ok(hub) = serde_json::from_slice::<HubEndpoint>(&data) else {
                continue;
            };
            if !(self.config.pid_is_alive)(hub.pid) {
                continue;
            }
            let has_port = hub.http_port.unwrap_or(0) > 0 || hub.https_port.unwrap_or(0) > 0;
            if !has_port || hub.csrf_token.is_empty() {
                continue;
            }
            hubs.push(hub);
        }
        hubs
    }

    async fn call_rpc(
        &self,
        hub: &HubEndpoint,
        method: &str,
        body: Value,
    ) -> Result<Map<String, Value>, AdapterError> {
        self.call_service_rpc(
            hub,
            "exa.language_server_pb.LanguageServerService",
            method,
            body,
        )
        .await
    }

    async fn call_service_rpc(
        &self,
        hub: &HubEndpoint,
        service: &str,
        method: &str,
        body: Value,
    ) -> Result<Map<String, Value>, AdapterError> {
        let mut urls = Vec::new();
        if let Some(p) = hub.http_port.filter(|&p| p > 0) {
            urls.push(format!("http://127.0.0.1:{p}/{service}/{method}"));
        }
        if let Some(p) = hub.https_port.filter(|&p| p > 0) {
            urls.push(format!("https://127.0.0.1:{p}/{service}/{method}"));
        }
        if urls.is_empty() {
            return Err(AdapterError::ClientUnavailable(
                AgentType::Antigravity,
                "Hub endpoint has no valid ports".to_string(),
            ));
        }

        let body_bytes = serde_json::to_vec(&body).map_err(|e| AdapterError::RpcFailed {
            agent: AgentType::Antigravity,
            method: method.to_string(),
            status_code: None,
            message: e.to_string(),
        })?;

        let headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Connect-Protocol-Version".to_string(), "1".to_string()),
            ("x-codeium-csrf-token".to_string(), hub.csrf_token.clone()),
            ("x-antigravity-csrf-token".to_string(), hub.csrf_token.clone()),
        ];

        let mut last_transport_err: Option<String> = None;
        for url in urls {
            let resp = match self.config.http_transport.post_json(&url, &headers, &body_bytes).await {
                Ok(r) => r,
                Err(e) => {
                    last_transport_err = Some(e);
                    continue;
                }
            };

            if !(200..300).contains(&resp.status) {
                let raw_text = String::from_utf8_lossy(&resp.body).to_string();
                return Err(AdapterError::RpcFailed {
                    agent: AgentType::Antigravity,
                    method: method.to_string(),
                    status_code: Some(resp.status),
                    message: if raw_text.is_empty() {
                        format!("HTTP {}", resp.status)
                    } else {
                        raw_text
                    },
                });
            }

            if resp.body.is_empty() {
                return Ok(Map::new());
            }
            let decoded: Value = serde_json::from_slice(&resp.body).map_err(|e| {
                AdapterError::RpcFailed {
                    agent: AgentType::Antigravity,
                    method: method.to_string(),
                    status_code: Some(resp.status),
                    message: e.to_string(),
                }
            })?;
            return Ok(decoded.as_object().cloned().unwrap_or_default());
        }

        Err(AdapterError::RpcFailed {
            agent: AgentType::Antigravity,
            method: method.to_string(),
            status_code: None,
            message: last_transport_err.unwrap_or_else(|| "Transport failed".to_string()),
        })
    }

    async fn resolve_conversation_id(&self, session_id: &str, hub: &HubEndpoint) -> Option<String> {
        if session_id.is_empty() {
            return None;
        }
        let payload = self
            .call_rpc(
                hub,
                "GetAllCascadeTrajectories",
                serde_json::json!({ "excludeSubtrajectories": true }),
            )
            .await
            .ok()?;
        let summaries = payload.get("trajectorySummaries")?.as_object()?;
        if summaries.contains_key(session_id) {
            return Some(session_id.to_string());
        }
        for (conv_id, val) in summaries {
            if val
                .as_object()
                .and_then(|o| o.get("trajectoryId"))
                .and_then(Value::as_str)
                == Some(session_id)
            {
                return Some(conv_id.clone());
            }
        }
        None
    }

    fn read_db_targets_and_sessions(
        &self,
    ) -> (Vec<DiscoveredTarget>, Vec<WildSession>, Vec<AdapterDiscoveryWarning>) {
        let reader = ReadOnlySqliteReader::new(&self.config.summaries_database_path);
        if !reader.exists() {
            return (Vec::new(), Vec::new(), Vec::new());
        }

        let mut targets = Vec::new();
        let mut sessions = Vec::new();
        let mut warnings = Vec::new();

        let res = (|| -> Result<(), String> {
            if !reader.table_exists("conversation_summaries")? {
                return Ok(());
            }
            let cols = reader.table_columns("conversation_summaries")?;
            if !cols.contains("conversation_id") {
                return Ok(());
            }
            let has_nesting = cols.contains("nesting_depth");
            let has_parent = cols.contains("parent_conversation_id");
            let has_agent_name = cols.contains("agent_name");
            let has_last_modified = cols.contains("last_modified_time");

            let mut where_parts = Vec::new();
            if has_nesting {
                where_parts.push("COALESCE(nesting_depth, 0) = 0");
            }
            if has_parent && !has_nesting {
                where_parts.push("(parent_conversation_id IS NULL OR parent_conversation_id = '')");
            }
            if has_agent_name {
                where_parts.push(
                    "(agent_name IS NULL OR TRIM(agent_name) = '' OR LOWER(TRIM(agent_name)) = 'antigravity')",
                );
            }

            let select_cols = [
                "conversation_id",
                if cols.contains("title") { "title" } else { "NULL" },
                if cols.contains("preview") { "preview" } else { "NULL" },
                if has_last_modified { "last_modified_time" } else { "NULL" },
                if cols.contains("workspace_uris") { "workspace_uris" } else { "NULL" },
                if cols.contains("status") { "status" } else { "NULL" },
                if cols.contains("project_id") { "project_id" } else { "NULL" },
                if cols.contains("killed") { "killed" } else { "0" },
            ]
            .join(", ");

            let mut sql = format!("SELECT {select_cols} FROM conversation_summaries");
            if !where_parts.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&where_parts.join(" AND "));
            }
            if has_last_modified {
                sql.push_str(" ORDER BY last_modified_time DESC");
            }
            sql.push_str(" LIMIT 200;");

            let rows = reader.query(&sql, &[])?;
            for row in rows {
                let Some(conv_id) = row.first().and_then(SqliteCell::as_opt_string).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let title = row.get(1).and_then(SqliteCell::as_opt_string).unwrap_or_default();
                let preview = sanitize_session_hint(
                    &row.get(2).and_then(SqliteCell::as_opt_string).unwrap_or_default(),
                );
                let modified_cell = row.get(3);
                let uris_json = row.get(4).and_then(SqliteCell::as_opt_string);
                let status_str = row.get(5).and_then(SqliteCell::as_opt_string).unwrap_or_default();
                let project_id = row
                    .get(6)
                    .and_then(SqliteCell::as_opt_string)
                    .filter(|s| !s.is_empty());
                let killed = row.get(7).and_then(SqliteCell::as_opt_i64).unwrap_or(0) != 0;

                let uris = decode_string_array_json(uris_json.as_deref());
                let parsed_ws = uris.iter().find_map(|u| Self::parse_workspace_uri(u));

                if let Some((mode, ref ssh_host, ref ws_path)) = parsed_ws {
                    let project_name = project_name_from_path(
                        ws_path,
                        project_id.as_deref().unwrap_or("Antigravity"),
                    );
                    let label = if mode == EnvironmentMode::ClientSsh {
                        format!("{project_name} (SSH: {})", ssh_host.as_deref().unwrap_or(""))
                    } else {
                        project_name.clone()
                    };
                    targets.push(DiscoveredTarget {
                        agent_type: AgentType::Antigravity,
                        project_name,
                        label,
                        environment_mode: mode,
                        ssh_host: ssh_host.clone(),
                        agent_project_id: project_id.clone(),
                        environment_id: None,
                        workspace_path: ws_path.clone(),
                    });
                }

                let last_active = parse_sqlite_timestamp(modified_cell).unwrap_or_else(TetherTime::now);
                let effective_title = if title.is_empty() {
                    parsed_ws
                        .as_ref()
                        .map(|(_, _, p)| project_name_from_path(p, &conv_id))
                        .unwrap_or_else(|| conv_id.clone())
                } else {
                    title
                };

                sessions.push(WildSession {
                    id: format!("antigravity:{conv_id}"),
                    agent_type: AgentType::Antigravity,
                    external_session_id: conv_id,
                    title: effective_title,
                    state: map_cascade_status(&status_str, killed, false),
                    environment_mode: parsed_ws.as_ref().map(|w| w.0).unwrap_or(EnvironmentMode::Local),
                    ssh_host: parsed_ws.as_ref().and_then(|w| w.1.clone()),
                    workspace_path: parsed_ws.map(|w| w.2),
                    agent_project_id: project_id,
                    environment_id: None,
                    last_hint: preview,
                    last_active_at: last_active,
                    source: "conversation_summaries".to_string(),
                });
            }
            Ok(())
        })();

        if let Err(msg) = res {
            warnings.push(AdapterDiscoveryWarning {
                agent_type: AgentType::Antigravity,
                stage: "conversation_summaries.db".to_string(),
                message: msg,
            });
        }

        (targets, sessions, warnings)
    }

    fn read_app_storage_targets(
        &self,
    ) -> (Vec<DiscoveredTarget>, Vec<String>, Vec<AdapterDiscoveryWarning>) {
        let mut targets = Vec::new();
        let mut ssh_hosts = Vec::new();
        let mut seen_hosts = HashSet::new();
        let mut warnings = Vec::new();

        let mut append_host = |raw: &str| {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && seen_hosts.insert(trimmed.to_string()) {
                ssh_hosts.push(trimmed.to_string());
            }
        };

        // 1. ssh_windows.json
        let ssh_windows_path = self.config.app_support_directory.join("ssh_windows.json");
        if ssh_windows_path.exists() {
            match fs::read(&ssh_windows_path).and_then(|d| {
                serde_json::from_slice::<Value>(&d)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            }) {
                Ok(val) => {
                    if let Some(windows) = val.get("windows").and_then(Value::as_array) {
                        for win in windows {
                            if let Some(host) = win.get("host").and_then(Value::as_str) {
                                append_host(host);
                            }
                        }
                    }
                }
                Err(e) => warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Antigravity,
                    stage: "ssh_windows.json".to_string(),
                    message: e.to_string(),
                }),
            }
        }

        // 2. app_storage.json
        let app_storage_path = self.config.app_support_directory.join("app_storage.json");
        if app_storage_path.exists() {
            match fs::read(&app_storage_path).and_then(|d| {
                serde_json::from_slice::<Value>(&d)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            }) {
                Ok(val) => {
                    if let Some(obj) = val.as_object() {
                        if let Some(Value::Array(hosts)) =
                            obj.get("ssh.recentHosts").and_then(decode_nested_json)
                        {
                            for h in hosts {
                                if let Some(s) = h.as_str() {
                                    append_host(s);
                                }
                            }
                        }
                        if let Some(Value::Array(conns)) =
                            obj.get("ssh.recentConnections").and_then(decode_nested_json)
                        {
                            for c in conns {
                                if let Some(h) = c.get("host").and_then(Value::as_str) {
                                    append_host(h);
                                }
                            }
                        }
                        if let Some(Value::Array(order)) =
                            obj.get("projectsOrder").and_then(decode_nested_json)
                        {
                            for item in order {
                                if let Some(s) = item.as_str() {
                                    if let Some((mode, ssh_host, ws_path)) =
                                        Self::parse_workspace_uri(s)
                                    {
                                        let name = project_name_from_path(&ws_path, s);
                                        let label = if mode == EnvironmentMode::ClientSsh {
                                            format!(
                                                "{name} (SSH: {})",
                                                ssh_host.as_deref().unwrap_or("")
                                            )
                                        } else {
                                            name.clone()
                                        };
                                        targets.push(DiscoveredTarget {
                                            agent_type: AgentType::Antigravity,
                                            project_name: name,
                                            label,
                                            environment_mode: mode,
                                            ssh_host,
                                            agent_project_id: None,
                                            environment_id: None,
                                            workspace_path: ws_path,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Antigravity,
                    stage: "app_storage.json".to_string(),
                    message: e.to_string(),
                }),
            }
        }

        // 3. app_storage.ssh-*.json
        if let Ok(entries) = fs::read_dir(&self.config.app_support_directory) {
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.starts_with("app_storage.ssh-")
                    || path.extension().and_then(|e| e.to_str()) != Some("json")
                {
                    continue;
                }
                if let Ok(data) = fs::read(&path) {
                    if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&data) {
                        if let Some(Value::Array(hosts)) =
                            obj.get("ssh.recentHosts").and_then(decode_nested_json)
                        {
                            for h in hosts {
                                if let Some(s) = h.as_str() {
                                    append_host(s);
                                }
                            }
                        }
                    }
                }
            }
        }

        (targets, ssh_hosts, warnings)
    }

    async fn discover_remote_ssh_targets(
        &self,
        host: &str,
    ) -> (Vec<DiscoveredTarget>, Option<AdapterDiscoveryWarning>) {
        if self
            .config
            .environment
            .get("TETHER_E2E_ISOLATED")
            .is_some_and(|v| v.trim() == "1")
        {
            return (Vec::new(), None);
        }

        // Read-only remote probe against live Antigravity SSH hub daemon (~/.gemini/antigravity/daemon/hub_*.json)
        const REMOTE_PY: &str = r#"import errno, json, os, pathlib, ssl, urllib.request
def pid_alive(pid):
    try:
        if not isinstance(pid, int) or pid <= 0: return True
        os.kill(pid, 0)
        return True
    except OSError as e:
        return e.errno == errno.EPERM
d = pathlib.Path.home() / ".gemini/antigravity/daemon"
hubs = sorted(d.glob("hub_*.json"), key=lambda p: p.stat().st_mtime, reverse=True) if d.exists() else []
files = hubs or (sorted(d.glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True) if d.exists() else [])
ssl_ctx = ssl._create_unverified_context()
out = []
for hf in files:
    try:
        cfg = json.loads(hf.read_text())
        if not pid_alive(cfg.get("pid")): continue
        token = cfg.get("csrfToken", "")
        urls = []
        if cfg.get("httpPort"): urls.append(f"http://127.0.0.1:{cfg['httpPort']}")
        if cfg.get("httpsPort"): urls.append(f"https://127.0.0.1:{cfg['httpsPort']}")
        for base in urls:
            try:
                hdrs = {"Content-Type": "application/json", "Connect-Protocol-Version": "1", "x-codeium-csrf-token": token, "x-antigravity-csrf-token": token}
                req = urllib.request.Request(f"{base}/exa.language_server_pb.LanguageServerService/ListProjects", data=b"{}", headers=hdrs)
                lp = json.loads(urllib.request.urlopen(req, timeout=2, context=ssl_ctx).read())
                ids = lp.get("projectIds") or [p["id"] for p in lp.get("projects", []) if "id" in p]
                if not ids: continue
                req2 = urllib.request.Request(f"{base}/exa.language_server_pb.LanguageServerService/ReadProjects", data=json.dumps({"ids": ids}).encode(), headers=hdrs)
                rp = json.loads(urllib.request.urlopen(req2, timeout=2, context=ssl_ctx).read())
                out = rp.get("projects", [])
                break
            except Exception:
                continue
        if out: break
    except Exception:
        continue
print(json.dumps(out, ensure_ascii=False))"#;

        let remote_cmd = format!("python3 -c '{}'", REMOTE_PY.replace('\'', "'\"'\"'"));
        let result = match self
            .run_ssh_with_recovery(host, remote_cmd, 4, 6_000)
            .await
        {
            Ok(res) => res,
            Err(err) => {
                return (
                    Vec::new(),
                    Some(AdapterDiscoveryWarning {
                        agent_type: AgentType::Antigravity,
                        stage: format!("ssh:{host}"),
                        message: format!("SSH remote project probe failed: {err}"),
                    }),
                );
            }
        };

        if result.exit_code != 0 {
            return (
                Vec::new(),
                Some(AdapterDiscoveryWarning {
                    agent_type: AgentType::Antigravity,
                    stage: format!("ssh:{host}"),
                    message: format!(
                        "SSH host '{host}' unreachable for Antigravity project discovery (exit {})",
                        result.exit_code
                    ),
                }),
            );
        }

        let stdout_str = String::from_utf8_lossy(&result.stdout);
        let parsed: Value = match serde_json::from_str(stdout_str.trim()) {
            Ok(v) => v,
            Err(_) => return (Vec::new(), None),
        };
        let Some(projects) = parsed.as_array() else {
            return (Vec::new(), None);
        };

        let mut targets = Vec::new();
        for proj_val in projects {
            let Some(proj) = proj_val.as_object() else { continue };
            let Some(proj_id) = proj.get("id").and_then(Value::as_str) else { continue };
            if proj_id == "outside-of-project" || proj_id == "default-cli-project" {
                continue;
            }
            let raw_name = proj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let proj_name = raw_name.unwrap_or(proj_id);

            let resources = proj
                .get("projectResources")
                .and_then(Value::as_object)
                .and_then(|r| r.get("resources"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            let mut emitted = false;
            for res_val in resources {
                let Some(folder_uri) = extract_resource_folder_uri(&res_val) else {
                    continue;
                };
                let Some((_, _, ws_path)) = Self::parse_workspace_uri(folder_uri) else {
                    continue;
                };
                let display_name = if raw_name.is_some() {
                    proj_name.to_string()
                } else {
                    project_name_from_path(&ws_path, proj_name)
                };
                targets.push(DiscoveredTarget {
                    agent_type: AgentType::Antigravity,
                    project_name: display_name.clone(),
                    label: format!("{display_name} (SSH: {host})"),
                    environment_mode: EnvironmentMode::ClientSsh,
                    ssh_host: Some(host.to_string()),
                    agent_project_id: Some(proj_id.to_string()),
                    environment_id: Some(host.to_string()),
                    workspace_path: ws_path,
                });
                emitted = true;
            }

            if !emitted {
                targets.push(DiscoveredTarget {
                    agent_type: AgentType::Antigravity,
                    project_name: proj_name.to_string(),
                    label: format!("{proj_name} (SSH: {host})"),
                    environment_mode: EnvironmentMode::ClientSsh,
                    ssh_host: Some(host.to_string()),
                    agent_project_id: Some(proj_id.to_string()),
                    environment_id: Some(host.to_string()),
                    workspace_path: String::new(),
                });
            }
        }

        (targets, None)
    }

    async fn discover_remote_ssh_wild_sessions(
        &self,
        host: &str,
    ) -> (Vec<WildSession>, Option<AdapterDiscoveryWarning>) {
        if self
            .config
            .environment
            .get("TETHER_E2E_ISOLATED")
            .is_some_and(|v| v.trim() == "1")
        {
            return (Vec::new(), None);
        }

        // Single read-only SSH probe collecting live remote trajectories + remote conversation_summaries.db
        const REMOTE_SESSIONS_PY: &str = r#"import errno, json, os, pathlib, sqlite3, ssl, urllib.request
def pid_alive(pid):
    try:
        if not isinstance(pid, int) or pid <= 0: return True
        os.kill(pid, 0)
        return True
    except OSError as e:
        return e.errno == errno.EPERM
home = pathlib.Path.home()
rpc_map = {}
d = home / ".gemini/antigravity/daemon"
hubs = sorted(d.glob("hub_*.json"), key=lambda p: p.stat().st_mtime, reverse=True) if d.exists() else []
files = hubs or (sorted(d.glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True) if d.exists() else [])
ssl_ctx = ssl._create_unverified_context()
for hf in files:
    try:
        cfg = json.loads(hf.read_text())
        if not pid_alive(cfg.get("pid")): continue
        token = cfg.get("csrfToken", "")
        urls = []
        if cfg.get("httpPort"): urls.append(f"http://127.0.0.1:{cfg['httpPort']}")
        if cfg.get("httpsPort"): urls.append(f"https://127.0.0.1:{cfg['httpsPort']}")
        for base in urls:
            try:
                req = urllib.request.Request(
                    f"{base}/exa.language_server_pb.LanguageServerService/GetAllCascadeTrajectories",
                    data=json.dumps({"excludeSubtrajectories": True}).encode(),
                    headers={"Content-Type": "application/json", "Connect-Protocol-Version": "1", "x-codeium-csrf-token": token, "x-antigravity-csrf-token": token},
                )
                res = json.loads(urllib.request.urlopen(req, timeout=2.5, context=ssl_ctx).read())
                ts = res.get("trajectorySummaries")
                if isinstance(ts, dict):
                    rpc_map = ts
                    break
            except Exception:
                continue
        if rpc_map: break
    except Exception:
        continue

db_rows = []
db = home / ".gemini/antigravity/conversation_summaries.db"
if db.exists():
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=2.0)
        cur = conn.cursor()
        cols = {r[1] for r in cur.execute("PRAGMA table_info(conversation_summaries)").fetchall()}
        if "conversation_id" in cols:
            where = []
            if "nesting_depth" in cols:
                where.append("COALESCE(nesting_depth, 0) = 0")
            elif "parent_conversation_id" in cols:
                where.append("(parent_conversation_id IS NULL OR parent_conversation_id = '')")
            if "agent_name" in cols:
                where.append("(agent_name IS NULL OR TRIM(agent_name) = '' OR LOWER(TRIM(agent_name)) = 'antigravity')")
            sel = [
                "conversation_id",
                "title" if "title" in cols else "NULL",
                "preview" if "preview" in cols else "NULL",
                "last_modified_time" if "last_modified_time" in cols else "NULL",
                "workspace_uris" if "workspace_uris" in cols else "NULL",
                "status" if "status" in cols else "NULL",
                "project_id" if "project_id" in cols else "NULL",
                "killed" if "killed" in cols else "0",
            ]
            sql = f"SELECT {', '.join(sel)} FROM conversation_summaries"
            if where:
                sql += " WHERE " + " AND ".join(where)
            if "last_modified_time" in cols:
                sql += " ORDER BY last_modified_time DESC"
            sql += " LIMIT 120"
            for r in cur.execute(sql).fetchall():
                db_rows.append({
                    "conversation_id": r[0],
                    "title": r[1],
                    "preview": r[2],
                    "last_modified_time": r[3],
                    "workspace_uris": r[4],
                    "status": r[5],
                    "project_id": r[6],
                    "killed": bool(r[7]) if r[7] is not None else False,
                })
        conn.close()
    except Exception:
        pass

print(json.dumps({"rpc": rpc_map, "db": db_rows}, ensure_ascii=False))"#;

        let remote_cmd = format!(
            "python3 -c '{}'",
            REMOTE_SESSIONS_PY.replace('\'', "'\"'\"'")
        );
        let result = match self
            .run_ssh_with_recovery(host, remote_cmd, 4, 7_000)
            .await
        {
            Ok(res) => res,
            Err(err) => {
                return (
                    Vec::new(),
                    Some(AdapterDiscoveryWarning {
                        agent_type: AgentType::Antigravity,
                        stage: format!("ssh_sessions:{host}"),
                        message: format!("SSH remote session probe failed: {err}"),
                    }),
                );
            }
        };

        if result.exit_code != 0 {
            return (
                Vec::new(),
                Some(AdapterDiscoveryWarning {
                    agent_type: AgentType::Antigravity,
                    stage: format!("ssh_sessions:{host}"),
                    message: format!(
                        "SSH host '{host}' unreachable for Antigravity session discovery (exit {})",
                        result.exit_code
                    ),
                }),
            );
        }

        let stdout_str = String::from_utf8_lossy(&result.stdout);
        let parsed: Value = match serde_json::from_str(stdout_str.trim()) {
            Ok(v) => v,
            Err(_) => return (Vec::new(), None),
        };

        let mut by_id: HashMap<String, WildSession> = HashMap::new();
        let agy_host = AntigravityHost::Ssh(host.to_string());

        // 1. Live remote hub trajectories parsed by the exact same unified parser as Local
        if let Some(summaries) = parsed.get("rpc").and_then(Value::as_object) {
            Self::parse_trajectory_summaries_for_host(&agy_host, summaries, &mut by_id);
        }

        // 2. Remote conversation_summaries.db rows (historical + recent titles/previews)
        if let Some(db_rows) = parsed.get("db").and_then(Value::as_array) {
            for row_val in db_rows {
                let Some(row) = row_val.as_object() else { continue };
                let Some(conv_id) = row
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                else {
                    continue;
                };
                let title = row
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let preview = sanitize_session_hint(
                    row.get("preview")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                );
                let status_str = row.get("status").and_then(Value::as_str).unwrap_or("");
                let killed = row.get("killed").and_then(Value::as_bool).unwrap_or(false);
                let project_id = row
                    .get("project_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let uris = decode_string_array_json(row.get("workspace_uris").and_then(Value::as_str));
                let ws_path = uris
                    .iter()
                    .find_map(|u| Self::parse_workspace_uri(u))
                    .map(|(_, _, p)| p);
                let last_active = row
                    .get("last_modified_time")
                    .and_then(|v| {
                        v.as_str()
                            .and_then(TetherTime::parse_iso8601)
                            .or_else(|| {
                                v.as_i64().filter(|&iv| iv > 0).map(|iv| {
                                    let ms = if iv >= 10_000_000_000 { iv } else { iv * 1000 };
                                    TetherTime::from_millis(ms)
                                })
                            })
                    })
                    .unwrap_or_else(TetherTime::now);

                let effective_title = if title.is_empty() {
                    ws_path
                        .as_deref()
                        .map(|p| project_name_from_path(p, &conv_id))
                        .unwrap_or_else(|| conv_id.clone())
                } else {
                    title
                };

                if let Some(existing) = by_id.get_mut(&conv_id) {
                    if !effective_title.is_empty()
                        && (existing.title == "Antigravity Session" || existing.title.is_empty())
                    {
                        existing.title = effective_title;
                    }
                    if existing.last_hint.is_empty() && !preview.is_empty() {
                        existing.last_hint = preview;
                    }
                    if existing.agent_project_id.is_none() {
                        existing.agent_project_id = project_id;
                    }
                    if existing.workspace_path.is_none() {
                        existing.workspace_path = ws_path;
                    }
                } else {
                    by_id.insert(
                        conv_id.clone(),
                        WildSession {
                            id: format!("antigravity:{conv_id}"),
                            agent_type: AgentType::Antigravity,
                            external_session_id: conv_id,
                            title: effective_title,
                            state: map_cascade_status(status_str, killed, false),
                            environment_mode: EnvironmentMode::ClientSsh,
                            ssh_host: Some(host.to_string()),
                            workspace_path: ws_path,
                            agent_project_id: project_id,
                            environment_id: Some(host.to_string()),
                            last_hint: preview,
                            last_active_at: last_active,
                            source: format!("ssh_db:{host}"),
                        },
                    );
                }
            }
        }

        (by_id.into_values().collect(), None)
    }

    async fn dispatch_remote_ssh_session(
        &self,
        host: &str,
        request: &SessionDispatchRequest,
    ) -> Result<SessionDispatchResult, AdapterError> {
        let target = &request.target;
        let mut create_body = Map::new();
        if let Some(ap) = target
            .agent_project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("ssh-"))
        {
            create_body.insert("projectId".to_string(), Value::String(ap.to_string()));
        }
        let explicit_title = request.label.trim();
        if !explicit_title.is_empty() && explicit_title != target.label.trim() {
            create_body.insert("title".to_string(), Value::String(explicit_title.to_string()));
        }
        if !request.prompt.trim().is_empty() {
            create_body.insert(
                "prompt".to_string(),
                serde_json::json!([{ "text": request.prompt }]),
            );
        }

        let payload_json = serde_json::to_string(&Value::Object(create_body)).map_err(|e| {
            AdapterError::RpcFailed {
                agent: AgentType::Antigravity,
                method: "CreateConversation".to_string(),
                status_code: None,
                message: e.to_string(),
            }
        })?;
        // Hex-encode JSON payload so arbitrary Unicode/newlines/quotes cross SSH safely without escaping hazards
        let payload_hex: String = payload_json
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        const REMOTE_DISPATCH_PY: &str = r#"import errno, json, os, pathlib, ssl, sys, urllib.error, urllib.request
def pid_alive(pid):
    try:
        if not isinstance(pid, int) or pid <= 0: return True
        os.kill(pid, 0)
        return True
    except OSError as e:
        return e.errno == errno.EPERM
body = bytes.fromhex(sys.argv[1])
d = pathlib.Path.home() / ".gemini/antigravity/daemon"
hubs = sorted(d.glob("hub_*.json"), key=lambda p: p.stat().st_mtime, reverse=True) if d.exists() else []
files = hubs or (sorted(d.glob("*.json"), key=lambda p: p.stat().st_mtime, reverse=True) if d.exists() else [])
ssl_ctx = ssl._create_unverified_context()
last_err = "No live Antigravity daemon found on remote SSH host"
for hf in files:
    try:
        cfg = json.loads(hf.read_text())
        if not pid_alive(cfg.get("pid")): continue
        token = cfg.get("csrfToken", "")
        urls = []
        if cfg.get("httpPort"): urls.append(f"http://127.0.0.1:{cfg['httpPort']}")
        if cfg.get("httpsPort"): urls.append(f"https://127.0.0.1:{cfg['httpsPort']}")
        for base in urls:
            try:
                req = urllib.request.Request(
                    f"{base}/product.v1.ConversationService/CreateConversation",
                    data=body,
                    headers={
                        "Content-Type": "application/json",
                        "Connect-Protocol-Version": "1",
                        "x-antigravity-csrf-token": token,
                        "x-codeium-csrf-token": token,
                    },
                )
                raw = urllib.request.urlopen(req, timeout=8, context=ssl_ctx).read().decode("utf-8", "replace")
                print(raw)
                sys.exit(0)
            except urllib.error.HTTPError as e:
                err_body = e.read().decode("utf-8", "replace")
                last_err = f"HTTP {e.code}: {err_body}"
                if e.code < 500:
                    print(json.dumps({"error": last_err}, ensure_ascii=False))
                    sys.exit(1)
            except Exception as e:
                last_err = str(e)
                continue
    except Exception as e:
        last_err = str(e)
        continue
print(json.dumps({"error": last_err}, ensure_ascii=False))
sys.exit(1)"#;

        let remote_cmd = format!(
            "python3 -c '{}' {}",
            REMOTE_DISPATCH_PY.replace('\'', "'\"'\"'"),
            payload_hex
        );
        let out = self
            .run_ssh_with_recovery(host, remote_cmd, 5, 15_000)
            .await
            .map_err(|e| AdapterError::RpcFailed {
                agent: AgentType::Antigravity,
                method: "CreateConversation(SSH)".to_string(),
                status_code: None,
                message: e,
            })?;

        let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let parsed: Value = serde_json::from_str(&stdout_str).unwrap_or(Value::Null);

        if out.exit_code != 0 {
            let err_msg = parsed
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    let stderr_str = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if !stderr_str.is_empty() {
                        stderr_str
                    } else if !stdout_str.is_empty() {
                        stdout_str
                    } else {
                        format!("SSH dispatch to '{host}' failed with exit {}", out.exit_code)
                    }
                });
            return Err(AdapterError::RpcFailed {
                agent: AgentType::Antigravity,
                method: "CreateConversation(SSH)".to_string(),
                status_code: None,
                message: err_msg,
            });
        }

        let conv_id = first_non_empty(&[
            parsed
                .get("conversation")
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str),
            parsed.get("conversationId").and_then(Value::as_str),
            parsed.get("cascadeId").and_then(Value::as_str),
        ])
        .ok_or_else(|| AdapterError::RpcFailed {
            agent: AgentType::Antigravity,
            method: "CreateConversation(SSH)".to_string(),
            status_code: None,
            message: format!("Missing conversation.id in remote SSH response: {stdout_str}"),
        })?;

        Ok(SessionDispatchResult {
            external_session_id: conv_id,
            initial_state: SessionState::Running,
            hint: format!("Dispatched to Antigravity (SSH: {host})"),
            environment_mode: EnvironmentMode::ClientSsh,
            ssh_host: Some(host.to_string()),
            workspace_path: (!target.workspace_path.is_empty())
                .then(|| target.workspace_path.clone()),
        })
    }

    pub fn parse_workspace_uri(raw: &str) -> Option<(EnvironmentMode, Option<String>, String)> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with("file://") {
            let parsed = Url::parse(trimmed).ok()?;
            let path = parsed
                .to_file_path()
                .ok()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| percent_decode_path(parsed.path()));
            return Some((EnvironmentMode::Local, None, path));
        }

        if trimmed.to_ascii_lowercase().starts_with("vscode-remote://") {
            let after_scheme = &trimmed["vscode-remote://".len()..];
            let auth_end = after_scheme
                .find(['/', '?', '#'])
                .unwrap_or(after_scheme.len());
            let raw_auth = &after_scheme[..auth_end];
            if raw_auth.ends_with(':') {
                return None;
            }
            let rest = &after_scheme[auth_end..];
            let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
            let path = percent_decode_path(&rest[..path_end]);

            let decoded_auth = percent_decode_path(raw_auth);
            let prefix = "ssh-remote+";
            if decoded_auth.to_ascii_lowercase().starts_with(prefix) {
                let ssh_host = &decoded_auth[prefix.len()..];
                let trimmed_host = ssh_host.trim();
                if !trimmed_host.is_empty()
                    && !ssh_host.chars().any(char::is_whitespace)
                    && !trimmed_host.starts_with(':')
                    && !trimmed_host.starts_with('@')
                    && !trimmed_host.ends_with(':')
                {
                    return Some((
                        EnvironmentMode::ClientSsh,
                        Some(ssh_host.to_string()),
                        path,
                    ));
                }
            }
            return None;
        }

        if trimmed.starts_with('/') {
            return Some((EnvironmentMode::Local, None, trimmed.to_string()));
        }
        None
    }

    pub fn build_workspace_uri(target: &WorkspaceTarget) -> Option<String> {
        match target.environment_mode {
            EnvironmentMode::Local => {
                let p = target.workspace_path.trim();
                if p.is_empty() {
                    return None;
                }
                Url::from_file_path(p).ok().map(|u| u.to_string())
            }
            EnvironmentMode::ClientSsh => {
                let host = target.ssh_host.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
                let raw_path = target.workspace_path.trim();
                let norm_path = if raw_path.is_empty() {
                    "/".to_string()
                } else if raw_path.starts_with('/') {
                    raw_path.to_string()
                } else {
                    format!("/{raw_path}")
                };
                let encoded = percent_encode_path(&norm_path);
                Some(format!("vscode-remote://ssh-remote+{host}{encoded}"))
            }
        }
    }
}

#[async_trait]
impl AgentAdapter for AntigravityAdapter {
    fn agent_type(&self) -> AgentType {
        AgentType::Antigravity
    }

    async fn discover_targets(&self) -> (Vec<DiscoveredTarget>, Vec<AdapterDiscoveryWarning>) {
        let mut targets = Vec::new();
        let mut warnings = Vec::new();
        let hubs = self.discover_live_hubs();
        let (storage_targets, storage_ssh_hosts, storage_warnings) = self.read_app_storage_targets();

        if !hubs.is_empty() {
            let mut responsive_hub: Option<HubEndpoint> = None;
            let mut last_list_err: Option<AdapterError> = None;

            for hub in &hubs {
                match self.call_rpc(hub, "ListProjects", serde_json::json!({})).await {
                    Ok(list_payload) => {
                        let mut project_ids = get_string_array(&list_payload, "projectIds");
                        if project_ids.is_empty() {
                            if let Some(arr) = list_payload.get("projects").and_then(Value::as_array) {
                                for p in arr {
                                    if let Some(pid) = p.get("id").and_then(Value::as_str) {
                                        project_ids.push(pid.to_string());
                                    }
                                }
                            }
                        }

                        if !project_ids.is_empty() {
                            if let Ok(read_payload) = self
                                .call_rpc(
                                    hub,
                                    "ReadProjects",
                                    serde_json::json!({ "ids": project_ids }),
                                )
                                .await
                            {
                                if let Some(projects) =
                                    read_payload.get("projects").and_then(Value::as_array)
                                {
                                    for proj_val in projects {
                                        let Some(proj) = proj_val.as_object() else { continue };
                                        let Some(proj_id) = proj.get("id").and_then(Value::as_str) else {
                                            continue;
                                        };
                                        let raw_name = proj
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty());
                                        let proj_name = raw_name.unwrap_or(proj_id);

                                        let resources = proj
                                            .get("projectResources")
                                            .and_then(Value::as_object)
                                            .and_then(|r| r.get("resources"))
                                            .and_then(Value::as_array)
                                            .cloned()
                                            .unwrap_or_default();

                                        let mut emitted = false;
                                        for res_val in resources {
                                            let Some(folder_uri) = extract_resource_folder_uri(&res_val) else {
                                                continue;
                                            };
                                            let Some((mode, ssh_host, ws_path)) =
                                                Self::parse_workspace_uri(folder_uri)
                                            else {
                                                continue;
                                            };
                                            let display_name = if raw_name.is_some() {
                                                proj_name.to_string()
                                            } else {
                                                project_name_from_path(&ws_path, proj_name)
                                            };
                                            let label = if mode == EnvironmentMode::ClientSsh {
                                                format!(
                                                    "{display_name} (SSH: {})",
                                                    ssh_host.as_deref().unwrap_or("")
                                                )
                                            } else {
                                                display_name.clone()
                                            };
                                            targets.push(DiscoveredTarget {
                                                agent_type: AgentType::Antigravity,
                                                project_name: display_name,
                                                label,
                                                environment_mode: mode,
                                                ssh_host,
                                                agent_project_id: Some(proj_id.to_string()),
                                                environment_id: None,
                                                workspace_path: ws_path,
                                            });
                                            emitted = true;
                                        }

                                        if !emitted
                                            && proj_id != "outside-of-project"
                                            && proj_id != "default-cli-project"
                                        {
                                            targets.push(DiscoveredTarget {
                                                agent_type: AgentType::Antigravity,
                                                project_name: proj_name.to_string(),
                                                label: proj_name.to_string(),
                                                environment_mode: EnvironmentMode::Local,
                                                ssh_host: None,
                                                agent_project_id: Some(proj_id.to_string()),
                                                environment_id: None,
                                                workspace_path: String::new(),
                                            });
                                        }
                                    }
                                }
                            }
                        }
                        responsive_hub = Some(hub.clone());
                        last_list_err = None;
                        break;
                    }
                    Err(err) => {
                        let transport_fail = is_hub_transport_failure(&err);
                        last_list_err = Some(err);
                        if transport_fail {
                            continue;
                        }
                        responsive_hub = Some(hub.clone());
                        break;
                    }
                }
            }

            if let Some(err) = last_list_err {
                warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Antigravity,
                    stage: "ListProjects".to_string(),
                    message: err.to_string(),
                });
            }

            // 2. ListEnvironments
            let env_hubs: Vec<HubEndpoint> = responsive_hub.map(|h| vec![h]).unwrap_or_else(|| hubs.clone());
            let mut last_env_err: Option<AdapterError> = None;
            for hub in &env_hubs {
                match self
                    .call_rpc(hub, "ListEnvironments", serde_json::json!({}))
                    .await
                {
                    Ok(env_payload) => {
                        if let Some(envs) = env_payload.get("environments").and_then(Value::as_array)
                        {
                            for env_val in envs {
                                let Some(env_obj) = env_val.as_object() else { continue };
                                let Some(env_id) = first_non_empty(&[
                                    env_obj.get("environmentId").and_then(Value::as_str),
                                    env_obj.get("id").and_then(Value::as_str),
                                    env_obj.get("ace").and_then(|a| a.get("vmId")).and_then(Value::as_str),
                                    env_obj.get("capsule").and_then(|c| c.get("capsuleId")).and_then(Value::as_str),
                                ]) else {
                                    continue;
                                };
                                let env_host = first_non_empty(&[
                                    env_obj.get("sshHost").and_then(Value::as_str),
                                    env_obj.get("host").and_then(Value::as_str),
                                    env_obj.get("ace").and_then(|a| a.get("sshHost")).and_then(Value::as_str),
                                    env_obj.get("ace").and_then(|a| a.get("host")).and_then(Value::as_str),
                                    env_obj.get("capsule").and_then(|c| c.get("sshHost")).and_then(Value::as_str),
                                    env_obj.get("capsule").and_then(|c| c.get("host")).and_then(Value::as_str),
                                ]);
                                let has_remote = env_host.is_some()
                                    || env_obj.get("ace").is_some_and(Value::is_object)
                                    || env_obj.get("capsule").is_some_and(Value::is_object);
                                let env_uris = get_string_array(env_obj, "workspaceUris");
                                let fallback_host = env_host.clone().or_else(|| {
                                    if has_remote && storage_ssh_hosts.len() == 1 {
                                        storage_ssh_hosts.first().cloned()
                                    } else {
                                        None
                                    }
                                });

                                if env_uris.is_empty() {
                                    if has_remote {
                                        let mut attached = false;
                                        let host_to_match = env_host.as_deref().or(fallback_host.as_deref());
                                        for t in targets.iter_mut() {
                                            if t.environment_id.is_none()
                                                && t.environment_mode == EnvironmentMode::ClientSsh
                                            {
                                                if let Some(hm) = host_to_match {
                                                    if !t
                                                        .ssh_host
                                                        .as_deref()
                                                        .is_some_and(|h| h.eq_ignore_ascii_case(hm))
                                                    {
                                                        continue;
                                                    }
                                                }
                                                t.environment_id = Some(env_id.clone());
                                                attached = true;
                                            }
                                        }
                                        if !attached {
                                            let host_label =
                                                fallback_host.clone().unwrap_or_else(|| env_id.clone());
                                            targets.push(DiscoveredTarget {
                                                agent_type: AgentType::Antigravity,
                                                project_name: format!("SSH: {host_label}"),
                                                label: format!("Antigravity (SSH: {host_label})"),
                                                environment_mode: EnvironmentMode::ClientSsh,
                                                ssh_host: Some(host_label),
                                                agent_project_id: None,
                                                environment_id: Some(env_id.clone()),
                                                workspace_path: String::new(),
                                            });
                                        }
                                    }
                                } else {
                                    for uri in env_uris {
                                        let Some((mode, parsed_host, ws_path)) =
                                            Self::parse_workspace_uri(&uri)
                                        else {
                                            continue;
                                        };
                                        let resolved_host = parsed_host.or_else(|| fallback_host.clone());
                                        let mut matched_existing = false;
                                        for t in targets.iter_mut() {
                                            if t.workspace_path == ws_path {
                                                t.environment_id = Some(env_id.clone());
                                                if t.environment_mode == EnvironmentMode::Local
                                                    && (mode == EnvironmentMode::ClientSsh
                                                        || has_remote
                                                        || resolved_host.as_deref().is_some_and(|h| !h.is_empty()))
                                                {
                                                    let eff_host = resolved_host
                                                        .clone()
                                                        .unwrap_or_else(|| env_id.clone());
                                                    t.environment_mode = EnvironmentMode::ClientSsh;
                                                    t.ssh_host = Some(eff_host.clone());
                                                    t.label = format!("{} (SSH: {eff_host})", t.project_name);
                                                }
                                                matched_existing = true;
                                            }
                                        }
                                        if !matched_existing {
                                            let proj_name = project_name_from_path(&ws_path, &env_id);
                                            let is_remote = mode == EnvironmentMode::ClientSsh
                                                || has_remote
                                                || resolved_host.as_deref().is_some_and(|h| !h.is_empty());
                                            if is_remote {
                                                let eff_host = resolved_host
                                                    .unwrap_or_else(|| env_id.clone());
                                                targets.push(DiscoveredTarget {
                                                    agent_type: AgentType::Antigravity,
                                                    project_name: proj_name.clone(),
                                                    label: format!("{proj_name} (SSH: {eff_host})"),
                                                    environment_mode: EnvironmentMode::ClientSsh,
                                                    ssh_host: Some(eff_host),
                                                    agent_project_id: None,
                                                    environment_id: Some(env_id.clone()),
                                                    workspace_path: ws_path,
                                                });
                                            } else {
                                                targets.push(DiscoveredTarget {
                                                    agent_type: AgentType::Antigravity,
                                                    project_name: proj_name.clone(),
                                                    label: proj_name,
                                                    environment_mode: EnvironmentMode::Local,
                                                    ssh_host: None,
                                                    agent_project_id: None,
                                                    environment_id: Some(env_id.clone()),
                                                    workspace_path: ws_path,
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        last_env_err = None;
                        break;
                    }
                    Err(err) => {
                        let transport_fail = is_hub_transport_failure(&err);
                        last_env_err = Some(err);
                        if transport_fail {
                            continue;
                        }
                        break;
                    }
                }
            }

            if let Some(err) = last_env_err {
                match &err {
                    AdapterError::RpcFailed {
                        status_code,
                        message,
                        ..
                    } if matches!(status_code, Some(404) | Some(501))
                        || message.to_ascii_lowercase().contains("unimplemented") =>
                    {
                        warnings.push(AdapterDiscoveryWarning {
                            agent_type: AgentType::Antigravity,
                            stage: "ListEnvironments".to_string(),
                            message: "ListEnvironments unimplemented on local Antigravity LanguageServer; falling back to local storage".to_string(),
                        });
                    }
                    _ => warnings.push(AdapterDiscoveryWarning {
                        agent_type: AgentType::Antigravity,
                        stage: "ListEnvironments".to_string(),
                        message: err.to_string(),
                    }),
                }
            }
        } else {
            warnings.push(AdapterDiscoveryWarning {
                agent_type: AgentType::Antigravity,
                stage: "discoverLiveHubs".to_string(),
                message: "No live Antigravity LanguageServer found; using read-only disk discovery"
                    .to_string(),
            });
        }

        // 3. Fallback / supplemental discovery from conversation_summaries.db
        let (db_targets, _, db_warnings) = self.read_db_targets_and_sessions();
        warnings.extend(db_warnings);
        targets.extend(db_targets);

        // 4. Discover remote Antigravity Desktop SSH projects for configured SSH hosts
        warnings.extend(storage_warnings);
        targets.extend(storage_targets);
        for host in storage_ssh_hosts {
            let (remote_targets, remote_warn) = self.discover_remote_ssh_targets(&host).await;
            if let Some(w) = remote_warn {
                warnings.push(w);
            }
            let found_remote = !remote_targets.is_empty();
            targets.extend(remote_targets);

            let covered = found_remote
                || targets.iter().any(|t| {
                    t.environment_mode == EnvironmentMode::ClientSsh
                        && (t.ssh_host.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&host))
                            || t.environment_id.as_deref() == Some(host.as_str()))
                });
            if !covered {
                targets.push(DiscoveredTarget {
                    agent_type: AgentType::Antigravity,
                    project_name: format!("SSH: {host}"),
                    label: format!("Antigravity (SSH: {host})"),
                    environment_mode: EnvironmentMode::ClientSsh,
                    ssh_host: Some(host.clone()),
                    agent_project_id: Some(format!("ssh-{host}")),
                    environment_id: Some(host),
                    workspace_path: String::new(),
                });
            }
        }

        (deduplicate_targets(targets), warnings)
    }

    async fn discover_wild_sessions(&self) -> (Vec<WildSession>, Vec<AdapterDiscoveryWarning>) {
        let mut warnings = Vec::new();
        let mut by_ext_id: HashMap<String, WildSession> = HashMap::new();

        let hubs = self.discover_live_hubs();
        if !hubs.is_empty() {
            let mut last_err: Option<AdapterError> = None;
            for hub in &hubs {
                match self
                    .call_rpc(
                        hub,
                        "GetAllCascadeTrajectories",
                        serde_json::json!({ "excludeSubtrajectories": true }),
                    )
                    .await
                {
                    Ok(payload) => {
                        if let Some(summaries) =
                            payload.get("trajectorySummaries").and_then(Value::as_object)
                        {
                            Self::parse_trajectory_summaries_for_host(
                                &AntigravityHost::Local,
                                summaries,
                                &mut by_ext_id,
                            );
                        }
                        last_err = None;
                        break;
                    }
                    Err(err) => {
                        let transport_fail = is_hub_transport_failure(&err);
                        last_err = Some(err);
                        if transport_fail {
                            continue;
                        }
                        break;
                    }
                }
            }
            if let Some(err) = last_err {
                warnings.push(AdapterDiscoveryWarning {
                    agent_type: AgentType::Antigravity,
                    stage: "GetAllCascadeTrajectories".to_string(),
                    message: err.to_string(),
                });
            }
        } else {
            warnings.push(AdapterDiscoveryWarning {
                agent_type: AgentType::Antigravity,
                stage: "discoverLiveHubs".to_string(),
                message: "Antigravity LanguageServer not running; using conversation_summaries.db fallback".to_string(),
            });
        }

        let (_, db_sessions, db_warnings) = self.read_db_targets_and_sessions();
        warnings.extend(db_warnings);
        for db_sess in db_sessions {
            if let Some(existing) = by_ext_id.get_mut(&db_sess.external_session_id) {
                if !db_sess.title.is_empty()
                    && (existing.title == "Antigravity Session" || existing.title.is_empty())
                {
                    existing.title = db_sess.title;
                }
                if existing.last_hint.is_empty() && !db_sess.last_hint.is_empty() {
                    existing.last_hint = db_sess.last_hint;
                }
                if existing.agent_project_id.is_none() {
                    existing.agent_project_id = db_sess.agent_project_id;
                }
                if existing.workspace_path.is_none() {
                    existing.workspace_path = db_sess.workspace_path;
                    existing.environment_mode = db_sess.environment_mode;
                    existing.ssh_host = db_sess.ssh_host;
                }
            } else {
                by_ext_id.insert(db_sess.external_session_id.clone(), db_sess);
            }
        }

        // 3. Discover remote Antigravity Desktop SSH wild sessions for configured SSH hosts
        let (_, storage_ssh_hosts, storage_warnings) = self.read_app_storage_targets();
        warnings.extend(storage_warnings);
        for host in storage_ssh_hosts {
            let (remote_sessions, remote_warn) =
                self.discover_remote_ssh_wild_sessions(&host).await;
            if let Some(w) = remote_warn {
                warnings.push(w);
            }
            for remote_sess in remote_sessions {
                by_ext_id
                    .entry(remote_sess.external_session_id.clone())
                    .or_insert(remote_sess);
            }
        }

        let mut sorted: Vec<WildSession> = by_ext_id.into_values().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.last_active_at));
        (sorted, warnings)
    }

    async fn dispatch_session(
        &self,
        request: &SessionDispatchRequest,
    ) -> Result<SessionDispatchResult, AdapterError> {
        let target = &request.target;

        // Remote SSH Desktop targets dispatch directly against the remote host's Antigravity daemon
        if target.environment_mode == EnvironmentMode::ClientSsh {
            if let Some(host) = target
                .ssh_host
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return self.dispatch_remote_ssh_session(host, request).await;
            }
        }

        let hubs = self.discover_live_hubs();
        if hubs.is_empty() {
            return Err(AdapterError::ClientUnavailable(
                AgentType::Antigravity,
                format!(
                    "No live Antigravity LanguageServer found in {}",
                    self.config.daemon_directory.display()
                ),
            ));
        }

        // Tier 1: Official product.v1.ConversationService/CreateConversation
        let mut create_body = Map::new();
        if let Some(ap) = target
            .agent_project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            create_body.insert("projectId".to_string(), Value::String(ap.to_string()));
        }
        let explicit_title = request.label.trim();
        if !explicit_title.is_empty() && explicit_title != target.label.trim() {
            create_body.insert(
                "title".to_string(),
                Value::String(explicit_title.to_string()),
            );
        }
        if !request.prompt.trim().is_empty() {
            create_body.insert(
                "prompt".to_string(),
                serde_json::json!([{ "text": request.prompt }]),
            );
        }

        let mut should_fallback_legacy = false;
        let mut last_conv_err: Option<AdapterError> = None;
        for hub in &hubs {
            match self
                .call_service_rpc(
                    hub,
                    "product.v1.ConversationService",
                    "CreateConversation",
                    Value::Object(create_body.clone()),
                )
                .await
            {
                Ok(resp) => {
                    if let Some(conv_id) = first_non_empty(&[
                        resp.get("conversation")
                            .and_then(|c| c.get("id"))
                            .and_then(Value::as_str),
                        resp.get("conversationId").and_then(Value::as_str),
                        resp.get("id").and_then(Value::as_str),
                    ]) {
                        return Ok(SessionDispatchResult {
                            external_session_id: conv_id,
                            initial_state: SessionState::Running,
                            hint: "Dispatched to Antigravity".to_string(),
                            environment_mode: target.environment_mode,
                            ssh_host: target.ssh_host.clone(),
                            workspace_path: (!target.workspace_path.is_empty())
                                .then(|| target.workspace_path.clone()),
                        });
                    }
                }
                Err(err) => {
                    if is_hub_transport_failure(&err) {
                        last_conv_err = Some(err);
                        continue;
                    }
                    match &err {
                        AdapterError::RpcFailed {
                            status_code,
                            message,
                            ..
                        } if matches!(status_code, Some(404) | Some(501))
                            || message.to_ascii_lowercase().contains("unimplemented") =>
                        {
                            should_fallback_legacy = true;
                            break;
                        }
                        _ => return Err(err),
                    }
                }
            }
        }

        if !should_fallback_legacy {
            if let Some(err) = last_conv_err {
                return Err(err);
            }
        }

        // Tier 2: Legacy LanguageServerService/StartCascade + SendUserCascadeMessage fallback
        let workspace_uri = Self::build_workspace_uri(target);
        let mut start_body = Map::new();
        start_body.insert(
            "source".to_string(),
            Value::String("CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT".to_string()),
        );
        if let Some(uri) = workspace_uri {
            start_body.insert("workspaceUris".to_string(), serde_json::json!([uri]));
        }
        let mut env_cfg = Map::new();
        if let Some(ap) = target.agent_project_id.as_deref().filter(|s| !s.is_empty()) {
            start_body.insert("projectId".to_string(), Value::String(ap.to_string()));
            env_cfg.insert("projectId".to_string(), Value::String(ap.to_string()));
        }
        if let Some(eid) = target.environment_id.as_deref().filter(|s| !s.is_empty()) {
            start_body.insert("aceVmId".to_string(), Value::String(eid.to_string()));
            env_cfg.insert("environmentId".to_string(), Value::String(eid.to_string()));
        }
        if !env_cfg.is_empty() {
            start_body.insert("projectEnvConfig".to_string(), Value::Object(env_cfg));
        }
        let explicit_title = request.label.trim();
        if !explicit_title.is_empty() && explicit_title != target.label.trim() {
            start_body.insert("title".to_string(), Value::String(explicit_title.to_string()));
        }

        let mut selected_hub = None;
        let mut start_resp = None;
        let mut last_err = None;
        for hub in &hubs {
            match self
                .call_rpc(hub, "StartCascade", Value::Object(start_body.clone()))
                .await
            {
                Ok(resp) => {
                    selected_hub = Some(hub.clone());
                    start_resp = Some(resp);
                    break;
                }
                Err(err) => {
                    if is_hub_transport_failure(&err) {
                        last_err = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }

        let (Some(hub), Some(start_resp)) = (selected_hub, start_resp) else {
            return Err(last_err.unwrap_or_else(|| {
                AdapterError::ClientUnavailable(
                    AgentType::Antigravity,
                    format!(
                        "No responsive Antigravity LanguageServer found in {}",
                        self.config.daemon_directory.display()
                    ),
                )
            }));
        };

        let cascade_id = first_non_empty(&[
            start_resp.get("cascadeId").and_then(Value::as_str),
            start_resp.get("conversationId").and_then(Value::as_str),
            start_resp.get("trajectoryId").and_then(Value::as_str),
        ])
        .ok_or_else(|| AdapterError::RpcFailed {
            agent: AgentType::Antigravity,
            method: "StartCascade".to_string(),
            status_code: None,
            message: "Missing cascadeId/conversationId/trajectoryId in StartCascade response"
                .to_string(),
        })?;

        let send_body = serde_json::json!({
            "cascadeId": cascade_id,
            "messageText": request.prompt,
            "items": [{ "text": request.prompt }]
        });
        let _ = self.call_rpc(&hub, "SendUserCascadeMessage", send_body).await?;

        Ok(SessionDispatchResult {
            external_session_id: cascade_id,
            initial_state: SessionState::Running,
            hint: "Dispatched to Antigravity".to_string(),
            environment_mode: target.environment_mode,
            ssh_host: target.ssh_host.clone(),
            workspace_path: (!target.workspace_path.is_empty())
                .then(|| target.workspace_path.clone()),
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

        let name_hints = vec!["Antigravity".to_string()];

        // Tier 1: Live local LS SmartFocusConversation + activateApplication
        // Skip for ClientSsh sessions because local LS does not own remote SSH trajectories
        // and may focus the wrong/parent window instead of letting Tier 1.5 AX `/c/<id>` run.
        let mut resolved_conv_id = session.external_session_id.clone();
        if effective_mode != EnvironmentMode::ClientSsh {
            let hubs = self.discover_live_hubs();
            if !hubs.is_empty() && !session.external_session_id.is_empty() {
                for hub in &hubs {
                    match self
                        .call_rpc(
                            hub,
                            "SmartFocusConversation",
                            serde_json::json!({ "cascadeId": session.external_session_id }),
                        )
                        .await
                    {
                        Ok(_) => {
                            let _ = self
                                .config
                                .window_controller
                                .activate_application(
                                    Some(&self.config.bundle_identifier),
                                    &name_hints,
                                )
                                .await;
                            return true;
                        }
                        Err(err) => {
                            if is_hub_transport_failure(&err) {
                                continue;
                            }
                            // Resolve legacy trajectoryId -> canonical conversationId for `/c/<id>` AX navigation
                            if let Some(mapped) = self
                                .resolve_conversation_id(&session.external_session_id, hub)
                                .await
                            {
                                resolved_conv_id = mapped;
                            }
                            break;
                        }
                    }
                }
            }
        }

        // Tier 1.5: Exact in-app conversation navigation via macOS Accessibility (`AXLink` `/c/<conversationId>`)
        if !resolved_conv_id.is_empty() || !session.label.is_empty() {
            let mut suffixes = Vec::new();
            if !resolved_conv_id.is_empty() {
                suffixes.push(format!("/c/{resolved_conv_id}"));
            }
            if !session.external_session_id.is_empty()
                && session.external_session_id != resolved_conv_id
            {
                suffixes.push(format!("/c/{}", session.external_session_id));
            }
            let title_hints = if session.label.trim().is_empty() {
                Vec::new()
            } else {
                vec![session.label.clone()]
            };
            if self
                .config
                .window_controller
                .focus_conversation_link(
                    Some(&self.config.bundle_identifier),
                    &name_hints,
                    &suffixes,
                    &title_hints,
                )
                .await
            {
                return true;
            }
        }

        // Tier 2: --ssh-host=<host> for client_ssh, or antigravity:// deep link for local
        if effective_mode == EnvironmentMode::ClientSsh {
            if let Some(host) = effective_host.filter(|h| !h.is_empty()) {
                if TestActivationGuard::is_suppressed_in_env(&self.config.environment)
                    && self.config.process_runner.is_production_runner()
                {
                    return true;
                }
                if self
                    .config
                    .process_runner
                    .launch_detached(
                        &self.config.antigravity_app_executable_path,
                        &[format!("--ssh-host={host}")],
                        &self.config.environment,
                        None,
                    )
                    .is_ok()
                {
                    let _ = self
                        .config
                        .window_controller
                        .activate_application(Some(&self.config.bundle_identifier), &name_hints)
                        .await;
                    return true;
                }
            }
        } else {
            let deep_link = if let Some(path) = effective_path.filter(|p| !p.is_empty()) {
                let norm = if path.starts_with('/') {
                    path.to_string()
                } else {
                    format!("/{path}")
                };
                format!("antigravity://file{}", percent_encode_path(&norm))
            } else {
                "antigravity://".to_string()
            };
            if self.config.url_opener.open(&deep_link).await {
                return true;
            }
        }

        // Tier 3: AXUIElement / AppleScript window-title raise
        let mut title_candidates = Vec::new();
        if effective_mode == EnvironmentMode::ClientSsh {
            if let Some(host) = effective_host.filter(|h| !h.is_empty()) {
                title_candidates.push(format!(" (SSH: {host})"));
                title_candidates.push(host.to_string());
            }
        }
        if let Some(path) = effective_path.filter(|p| !p.is_empty()) {
            let base = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if !base.is_empty() {
                title_candidates.push(base.to_string());
            }
        }
        if !session.label.is_empty() {
            title_candidates.push(session.label.clone());
        }
        if let Some(tl) = target.map(|t| t.label.as_str()).filter(|s| !s.is_empty()) {
            title_candidates.push(tl.to_string());
        }

        self.config
            .window_controller
            .raise_window(
                Some(&self.config.bundle_identifier),
                &name_hints,
                &title_candidates,
            )
            .await
    }
}

fn is_hub_transport_failure(err: &AdapterError) -> bool {
    matches!(
        err,
        AdapterError::ClientUnavailable(_, _)
            | AdapterError::RpcFailed {
                status_code: None,
                ..
            }
    )
}

fn extract_resource_folder_uri(res_val: &Value) -> Option<&str> {
    res_val
        .get("folderUri")
        .and_then(Value::as_str)
        .or_else(|| {
            res_val
                .get("gitFolder")
                .and_then(Value::as_object)
                .and_then(|g| g.get("folderUri"))
                .and_then(Value::as_str)
        })
}

fn decode_nested_json(val: &Value) -> Option<Value> {
    let mut current = val.clone();
    for _ in 0..3 {
        let Some(s) = current.as_str() else {
            return Some(current);
        };
        let trimmed = s.trim();
        if !(trimmed.starts_with('[') || trimmed.starts_with('{') || trimmed.starts_with('"')) {
            return Some(current);
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(parsed) => current = parsed,
            Err(_) => return Some(current),
        }
    }
    Some(current)
}

fn get_string_array(obj: &Map<String, Value>, key: &str) -> Vec<String> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn map_cascade_status(raw: &str, killed: bool, has_waiting_steps: bool) -> SessionState {
    if killed {
        return SessionState::Closed;
    }
    let upper = raw.trim().to_ascii_uppercase();
    if upper.contains("WAITING") {
        return SessionState::WaitingInput;
    }
    if upper.contains("FAIL") || upper.contains("ERROR") {
        return SessionState::Failed;
    }
    if matches!(
        upper.as_str(),
        "CASCADE_RUN_STATUS_RUNNING" | "CASCADE_RUN_STATUS_BUSY" | "CASCADE_RUN_STATUS_CANCELING"
    ) {
        return SessionState::Running;
    }
    if has_waiting_steps && upper != "CASCADE_RUN_STATUS_IDLE" {
        return SessionState::WaitingInput;
    }
    if upper == "CASCADE_RUN_STATUS_IDLE" {
        return SessionState::TurnDone;
    }
    if has_waiting_steps {
        SessionState::WaitingInput
    } else {
        SessionState::TurnDone
    }
}

fn is_subtrajectory(obj: &Map<String, Value>) -> bool {
    let Some(meta) = obj.get("trajectoryMetadata").and_then(Value::as_object) else {
        return false;
    };
    if meta.get("nestingDepth").and_then(Value::as_i64).unwrap_or(0) > 0 {
        return true;
    }
    if meta.get("subagentSpec").is_some_and(|v| !v.is_null()) {
        return true;
    }
    // Promoted side-topics / forked conversations can still retain parentConversationId
    // while having nestingDepth == 0 and a user-facing title/summary. Only treat as a
    // hidden subtrajectory when there is no user-facing title or summary.
    let has_parent = meta
        .get("parentConversationId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if has_parent {
        let has_user_title = first_non_empty(&[
            obj.get("title").and_then(Value::as_str),
            obj.get("summary").and_then(Value::as_str),
        ])
        .is_some();
        if !has_user_title {
            return true;
        }
    }
    false
}

fn extract_workspace_uri(obj: &Map<String, Value>) -> Option<String> {
    if let Some(workspaces) = obj.get("workspaces").and_then(Value::as_array) {
        for ws in workspaces {
            if let Some(uri) = ws
                .get("workspaceFolderAbsoluteUri")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                return Some(uri.to_string());
            }
        }
    }
    if let Some(meta) = obj.get("trajectoryMetadata").and_then(Value::as_object) {
        if let Some(workspaces) = meta.get("workspaces").and_then(Value::as_array) {
            for ws in workspaces {
                if let Some(uri) = ws
                    .get("workspaceFolderAbsoluteUri")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    return Some(uri.to_string());
                }
            }
        }
        if let Some(first) = get_string_array(meta, "workspaceUris")
            .into_iter()
            .find(|s| !s.is_empty())
        {
            return Some(first);
        }
    }
    None
}

fn parse_sqlite_timestamp(cell: Option<&SqliteCell>) -> Option<Timestamp> {
    match cell? {
        SqliteCell::Null => None,
        SqliteCell::Int64(iv) => {
            if *iv <= 0 {
                return None;
            }
            let ms = if *iv >= 10_000_000_000 { *iv } else { *iv * 1000 };
            Some(TetherTime::from_millis(ms))
        }
        SqliteCell::Double(dv) => {
            if !dv.is_finite() || *dv <= 0.0 {
                return None;
            }
            let ms = if *dv >= 10_000_000_000.0 {
                *dv as i64
            } else {
                (*dv * 1000.0).round() as i64
            };
            Some(TetherTime::from_millis(ms))
        }
        SqliteCell::Text(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            if let Some(dt) = TetherTime::parse_iso8601(trimmed) {
                return Some(dt);
            }
            if let Ok(num) = trimmed.parse::<f64>() {
                if num.is_finite() && num > 0.0 {
                    let ms = if num >= 10_000_000_000.0 {
                        num as i64
                    } else {
                        (num * 1000.0).round() as i64
                    };
                    return Some(TetherTime::from_millis(ms));
                }
            }
            None
        }
    }
}

fn decode_string_array_json(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
}

fn project_name_from_path(path: &str, fallback: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn sanitize_session_hint(raw: &str) -> String {
    crate::handoff::text_sanitizer::extract_human_text(raw)
}

fn first_non_empty(candidates: &[Option<&str>]) -> Option<String> {
    candidates
        .iter()
        .flatten()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

fn deduplicate_targets(targets: Vec<DiscoveredTarget>) -> Vec<DiscoveredTarget> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for t in targets {
        let norm_path = t.workspace_path.trim();
        let host = t
            .ssh_host
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        let key = if !norm_path.is_empty() {
            format!("{}|{}|{}|{}", t.agent_type.as_str(), t.environment_mode.as_str(), host, norm_path)
        } else {
            let fallback = t.agent_project_id.as_deref().unwrap_or(&t.label);
            format!("{}|{}|{}|{}", t.agent_type.as_str(), t.environment_mode.as_str(), host, fallback)
        };
        if seen.insert(key) {
            out.push(t);
        }
    }
    out
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode_path(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':' | b'@' | b'+' | b'=' | b',');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
