use crate::domain::*;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionLookupKey {
    pub agent_type: AgentType,
    pub external_session_id: String,
}

impl SessionLookupKey {
    pub fn new(agent_type: AgentType, external_session_id: impl Into<String>) -> Self {
        Self {
            agent_type,
            external_session_id: external_session_id.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DiscoveredTarget {
    pub agent_type: AgentType,
    pub project_name: String,
    pub label: String,
    pub environment_mode: EnvironmentMode,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub agent_project_id: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default)]
    pub workspace_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WildSession {
    pub id: String,
    pub agent_type: AgentType,
    pub external_session_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default = "default_turn_done")]
    pub state: SessionState,
    #[serde(default = "default_local_mode")]
    pub environment_mode: EnvironmentMode,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub agent_project_id: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default)]
    pub last_hint: String,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub last_active_at: Timestamp,
    #[serde(default = "default_adapter_source")]
    pub source: String,
}

fn default_turn_done() -> SessionState {
    SessionState::TurnDone
}

fn default_local_mode() -> EnvironmentMode {
    EnvironmentMode::Local
}

fn default_adapter_source() -> String {
    "adapter".to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverySource {
    LiveRpc,
    Database,
    #[default]
    Unknown,
}

impl WildSession {
    pub fn lookup_key(&self) -> SessionLookupKey {
        SessionLookupKey::new(self.agent_type, &self.external_session_id)
    }

    pub fn discovery_source(&self) -> DiscoverySource {
        if self.source == "ls_rpc" || self.source.starts_with("ssh_rpc:") {
            DiscoverySource::LiveRpc
        } else if self.source == "conversation_summaries"
            || self.source == "db"
            || self.source.starts_with("ssh_db:")
            || self.source.starts_with("sqlite")
        {
            DiscoverySource::Database
        } else {
            DiscoverySource::Unknown
        }
    }

    pub fn is_live_rpc(&self) -> bool {
        self.discovery_source() == DiscoverySource::LiveRpc
    }

    pub fn is_database_source(&self) -> bool {
        self.discovery_source() == DiscoverySource::Database
    }

    pub fn to_agent_session(&self) -> AgentSession {
        let effective_hint = if self.last_hint.is_empty() {
            self.title.clone()
        } else {
            self.last_hint.clone()
        };
        AgentSession {
            id: self.id.clone(),
            task_id: None,
            task_ids: Vec::new(),
            task_bindings: Vec::new(),
            target_id: None,
            agent_type: self.agent_type,
            external_session_id: self.external_session_id.clone(),
            label: self.title.clone(),
            state: self.state,
            ignored: false,
            extracted_urls: Vec::new(),
            last_hint: effective_hint,
            environment_mode: Some(self.environment_mode),
            ssh_host: self.ssh_host.clone(),
            workspace_path: self.workspace_path.clone(),
            environment_id: self.environment_id.clone(),
            last_active_at: self.last_active_at,
            last_event_seq: None,
            last_event_ts: None,
            created_at: self.last_active_at,
            updated_at: self.last_active_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDispatchRequest {
    pub task: TodoTask,
    pub target: WorkspaceTarget,
    pub prompt: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDispatchResult {
    pub external_session_id: String,
    pub initial_state: SessionState,
    pub hint: String,
    pub environment_mode: EnvironmentMode,
    pub ssh_host: Option<String>,
    pub workspace_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterDiscoveryWarning {
    pub agent_type: AgentType,
    pub stage: String,
    pub message: String,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AdapterError {
    #[error("{0} client unavailable: {1}")]
    ClientUnavailable(AgentType, String),
    #[error("{agent} RPC {method} failed{}: {message}", status_code.map(|c| format!(" (HTTP {c})")).unwrap_or_default())]
    RpcFailed {
        agent: AgentType,
        method: String,
        status_code: Option<u16>,
        message: String,
    },
    #[error("{0} dispatch unsupported: {1}")]
    DispatchUnsupported(AgentType, String),
    #[error("{agent} command '{command}' failed with exit code {exit_code}{}", if stderr.is_empty() { String::new() } else { format!(": {stderr}") })]
    ProcessFailed {
        agent: AgentType,
        command: String,
        exit_code: i32,
        stderr: String,
    },
    #[error("Invalid adapter configuration: {0}")]
    InvalidConfiguration(String),
}

#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn agent_type(&self) -> AgentType;
    async fn discover_targets(&self) -> (Vec<DiscoveredTarget>, Vec<AdapterDiscoveryWarning>);
    async fn discover_wild_sessions(&self) -> (Vec<WildSession>, Vec<AdapterDiscoveryWarning>);
    async fn dispatch_session(
        &self,
        request: &SessionDispatchRequest,
    ) -> Result<SessionDispatchResult, AdapterError>;
    async fn focus_session(&self, session: &AgentSession, target: Option<&WorkspaceTarget>) -> bool;
}

// MARK: - Testable I/O Abstractions

#[derive(Debug, Clone)]
pub struct HttpResponseData {
    pub status: u16,
    pub body: Vec<u8>,
}

#[async_trait]
pub trait HttpTransport: Send + Sync {
    async fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<HttpResponseData, String>;
}

pub struct ReqwestHttpTransport {
    client: reqwest::Client,
}

impl ReqwestHttpTransport {
    pub fn new(timeout_secs: u64, allow_insecure_localhost_https: bool) -> Self {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .no_proxy();
        if allow_insecure_localhost_https {
            builder = builder.danger_accept_invalid_certs(true);
        }
        let client = builder.build().unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

impl Default for ReqwestHttpTransport {
    fn default() -> Self {
        Self::new(3, true)
    }
}

#[async_trait]
impl HttpTransport for ReqwestHttpTransport {
    async fn post_json(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<HttpResponseData, String> {
        let mut req = self.client.post(url).body(body.to_vec());
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok(HttpResponseData {
            status,
            body: bytes,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnedLineResult {
    pub pid: i32,
    pub matched_line: Option<String>,
    pub exited_with_code: Option<i32>,
}

#[async_trait]
pub trait ProcessRunning: Send + Sync {
    fn is_production_runner(&self) -> bool {
        false
    }

    async fn run(
        &self,
        executable_path: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        current_directory: Option<&str>,
        timeout_ms: u64,
    ) -> Result<ProcessOutput, String>;

    fn launch_detached(
        &self,
        executable_path: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        current_directory: Option<&str>,
    ) -> Result<i32, String>;

    async fn spawn_and_read_line(
        &self,
        executable_path: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        current_directory: Option<&str>,
        timeout_ms: u64,
        match_line: Box<dyn for<'a> Fn(&'a str) -> bool + Send + Sync>,
    ) -> Result<SpawnedLineResult, String>;
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Default)]
pub struct TokioProcessRunner;

#[async_trait]
impl ProcessRunning for TokioProcessRunner {
    fn is_production_runner(&self) -> bool {
        true
    }

    async fn run(
        &self,
        executable_path: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        current_directory: Option<&str>,
        timeout_ms: u64,
    ) -> Result<ProcessOutput, String> {
        let mut cmd = tokio::process::Command::new(executable_path);
        cmd.args(arguments)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(dir) = current_directory.filter(|s| !s.is_empty()) {
            cmd.current_dir(dir);
        }
        let child = cmd.spawn().map_err(|e| e.to_string())?;
        match tokio::time::timeout(Duration::from_millis(timeout_ms.max(10)), child.wait_with_output()).await {
            Ok(Ok(out)) => Ok(ProcessOutput {
                exit_code: out.status.code().unwrap_or(-1),
                stdout: out.stdout,
                stderr: out.stderr,
            }),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Ok(ProcessOutput {
                exit_code: -1,
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
        }
    }

    fn launch_detached(
        &self,
        executable_path: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        current_directory: Option<&str>,
    ) -> Result<i32, String> {
        let mut cmd = std::process::Command::new(executable_path);
        cmd.args(arguments)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(dir) = current_directory.filter(|s| !s.is_empty()) {
            cmd.current_dir(dir);
        }
        let child = cmd.spawn().map_err(|e| e.to_string())?;
        Ok(child.id() as i32)
    }

    async fn spawn_and_read_line(
        &self,
        executable_path: &str,
        arguments: &[String],
        environment: &HashMap<String, String>,
        current_directory: Option<&str>,
        timeout_ms: u64,
        match_line: Box<dyn for<'a> Fn(&'a str) -> bool + Send + Sync>,
    ) -> Result<SpawnedLineResult, String> {
        let mut cmd = tokio::process::Command::new(executable_path);
        cmd.args(arguments)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(dir) = current_directory.filter(|s| !s.is_empty()) {
            cmd.current_dir(dir);
        }
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let pid = child.id().unwrap_or(0) as i32;
        let stdout = child.stdout.take().ok_or_else(|| "missing stdout pipe".to_string())?;
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();

        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms.max(10));
        loop {
            line.clear();
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                // Keep draining stdout in background so child doesn't SIGPIPE
                tokio::spawn(async move {
                    let mut sink = String::new();
                    while reader.read_line(&mut sink).await.unwrap_or(0) > 0 {
                        sink.clear();
                    }
                    let _ = child.wait().await;
                });
                return Ok(SpawnedLineResult {
                    pid,
                    matched_line: None,
                    exited_with_code: None,
                });
            }

            match tokio::time::timeout(remaining, reader.read_line(&mut line)).await {
                Ok(Ok(0)) => {
                    let status = child.wait().await.ok();
                    return Ok(SpawnedLineResult {
                        pid,
                        matched_line: None,
                        exited_with_code: status.and_then(|s| s.code()).or(Some(0)),
                    });
                }
                Ok(Ok(_)) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && match_line(trimmed) {
                        let matched = trimmed.to_string();
                        tokio::spawn(async move {
                            let mut sink = String::new();
                            while reader.read_line(&mut sink).await.unwrap_or(0) > 0 {
                                sink.clear();
                            }
                            let _ = child.wait().await;
                        });
                        return Ok(SpawnedLineResult {
                            pid,
                            matched_line: Some(matched),
                            exited_with_code: None,
                        });
                    }
                }
                Ok(Err(_)) => {
                    let status = child.wait().await.ok();
                    return Ok(SpawnedLineResult {
                        pid,
                        matched_line: None,
                        exited_with_code: status.and_then(|s| s.code()),
                    });
                }
                Err(_) => {
                    tokio::spawn(async move {
                        let mut sink = String::new();
                        while reader.read_line(&mut sink).await.unwrap_or(0) > 0 {
                            sink.clear();
                        }
                        let _ = child.wait().await;
                    });
                    return Ok(SpawnedLineResult {
                        pid,
                        matched_line: None,
                        exited_with_code: None,
                    });
                }
            }
        }
    }
}

#[async_trait]
pub trait AppWindowControlling: Send + Sync {
    async fn activate_application(
        &self,
        bundle_identifier: Option<&str>,
        name_hints: &[String],
    ) -> bool;

    async fn raise_window(
        &self,
        bundle_identifier: Option<&str>,
        name_hints: &[String],
        title_matching_any: &[String],
    ) -> bool;

    async fn focus_conversation_link(
        &self,
        _bundle_identifier: Option<&str>,
        _name_hints: &[String],
        _url_path_suffixes: &[String],
        _title_candidates: &[String],
    ) -> bool {
        false
    }
}

pub fn home_directory(env: &HashMap<String, String>) -> PathBuf {
    if let Some(h) = env.get("HOME").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return PathBuf::from(h);
    }
    if let Some(up) = env
        .get("USERPROFILE")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(up);
    }
    if let (Some(drive), Some(path)) = (
        env.get("HOMEDRIVE").map(|s| s.trim()).filter(|s| !s.is_empty()),
        env.get("HOMEPATH").map(|s| s.trim()).filter(|s| !s.is_empty()),
    ) {
        return PathBuf::from(format!("{drive}{path}"));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

pub fn expand_tilde(raw: &str, env: &HashMap<String, String>) -> String {
    if raw == "~" {
        return home_directory(env).to_string_lossy().to_string();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home_directory(env).join(rest).to_string_lossy().to_string();
    }
    raw.to_string()
}

pub fn default_tether_data_dir(env: &HashMap<String, String>) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home_directory(env).join("Library/Application Support/Tether")
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = env
            .get("APPDATA")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(appdata).join("Tether");
        }
        if env.get("HOME").is_some_and(|s| !s.trim().is_empty())
            || env.get("USERPROFILE").is_some_and(|s| !s.trim().is_empty())
        {
            return home_directory(env)
                .join("AppData")
                .join("Roaming")
                .join("Tether");
        }
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|s| !s.is_empty()) {
            return PathBuf::from(appdata).join("Tether");
        }
        home_directory(env)
            .join("AppData")
            .join("Roaming")
            .join("Tether")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = env
            .get("XDG_DATA_HOME")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(expand_tilde(xdg, env)).join("tether");
        }
        home_directory(env).join(".local/share/tether")
    }
}

pub fn default_antigravity_app_support_dir(env: &HashMap<String, String>) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home_directory(env).join("Library/Application Support/Antigravity")
    }
    #[cfg(windows)]
    {
        if let Some(appdata) = env
            .get("APPDATA")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(appdata).join("Antigravity");
        }
        if env.get("HOME").is_some_and(|s| !s.trim().is_empty())
            || env.get("USERPROFILE").is_some_and(|s| !s.trim().is_empty())
        {
            return home_directory(env)
                .join("AppData")
                .join("Roaming")
                .join("Antigravity");
        }
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|s| !s.is_empty()) {
            return PathBuf::from(appdata).join("Antigravity");
        }
        home_directory(env)
            .join("AppData")
            .join("Roaming")
            .join("Antigravity")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        home_directory(env).join(".config/Antigravity")
    }
}

pub fn ssh_executable_path() -> String {
    #[cfg(windows)]
    {
        if let Some(sys_root) = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR")) {
            let cand = PathBuf::from(sys_root)
                .join("System32")
                .join("OpenSSH")
                .join("ssh.exe");
            if cand.is_file() {
                return cand.to_string_lossy().to_string();
            }
        }
        "ssh.exe".to_string()
    }
    #[cfg(not(windows))]
    {
        "/usr/bin/ssh".to_string()
    }
}

pub fn is_executable_file(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        std::fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
    }
}

pub fn atomic_replace_file(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::rename(src, dst)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(Some(0)).collect();
        let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
}
