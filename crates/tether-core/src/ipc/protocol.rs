use crate::domain::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum IpcError {
    #[error("Socket path exceeds {max_bytes} UTF-8 bytes ({byte_count} bytes): {path}")]
    SocketPathTooLong {
        path: String,
        byte_count: usize,
        max_bytes: usize,
    },
    #[error("Path exists and is not a Unix socket: {0}")]
    PathIsNotSocket(String),
    #[error("A live Tether daemon is already listening on {0}")]
    DaemonAlreadyRunning(String),
    #[error("Socket {0} is busy or inaccessible (errno {1})")]
    SocketBusyOrInaccessible(String, i32),
    #[error("Failed to bind Unix socket {0} (errno {1})")]
    BindFailed(String, i32),
    #[error("Failed to listen on Unix socket {0} (errno {1})")]
    ListenFailed(String, i32),
    #[error("Failed to connect to Unix socket {0} (errno {1})")]
    ConnectFailed(String, i32),
    #[error("IPC request timed out after {0}ms")]
    Timeout(u64),
    #[error("IPC connection closed unexpectedly before response newline")]
    UnexpectedEof,
    #[error("Malformed IPC response: {0}")]
    MalformedResponse(String),
    #[error("IPC message exceeds maximum size ({0} bytes)")]
    MessageTooLarge(usize),
    #[error("IPC socket write failed (errno {0})")]
    WriteFailed(i32),
    #[error("IPC socket read failed (errno {0})")]
    ReadFailed(i32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcRequest {
    #[serde(default)]
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Map<String, Value>,
}

impl IpcRequest {
    pub fn new(method: impl Into<String>, params: Map<String, Value>) -> Self {
        Self {
            id: new_uuid(),
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl IpcResponse {
    pub fn success(id: impl Into<String>, result: Value) -> Self {
        Self {
            id: id.into(),
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCounts {
    pub attention: usize,
    pub running: usize,
    #[serde(default)]
    pub blocked: usize,
    pub in_review: usize,
    pub in_progress: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubSnapshot {
    pub counts: HubCounts,
    pub projects: Vec<Project>,
    pub targets: Vec<WorkspaceTarget>,
    pub tasks: Vec<TodoTask>,
    pub sessions: Vec<AgentSession>,
    pub wild_sessions: Vec<AgentSession>,
    pub rules: Vec<HandoffRule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubEventKind {
    SessionUpdated,
    SessionBound,
    SessionUnbound,
    SessionIgnoredChanged,
    WildSessionsUpdated,
    TaskUpdated,
    ProjectUpdated,
    TargetUpdated,
    RuleUpdated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubEvent {
    #[serde(default = "new_uuid")]
    pub id: String,
    pub kind: HubEventKind,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub timestamp: Timestamp,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub fired_triggers: Vec<HandoffTrigger>,
}

impl HubEvent {
    pub fn new(kind: HubEventKind) -> Self {
        Self {
            id: new_uuid(),
            kind,
            timestamp: TetherTime::now(),
            task_id: None,
            session_id: None,
            project_id: None,
            fired_triggers: Vec::new(),
        }
    }
}
