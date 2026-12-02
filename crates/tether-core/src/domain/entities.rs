use crate::domain::enums::*;
use crate::domain::value_types::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Project {
    #[serde(default = "new_uuid")]
    pub id: String,
    pub name: String,
    #[serde(default = "default_project_icon")]
    pub color_or_icon: String,
    #[serde(default)]
    pub default_target_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub post_actions: PostActions,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub created_at: Timestamp,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub updated_at: Timestamp,
}

fn default_project_icon() -> String {
    "folder".to_string()
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        let now = TetherTime::now();
        Self {
            id: new_uuid(),
            name: name.into(),
            color_or_icon: "folder".to_string(),
            default_target_id: None,
            pinned: false,
            post_actions: PostActions::default(),
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceTarget {
    #[serde(default = "new_uuid")]
    pub id: String,
    pub project_id: String,
    pub label: String,
    pub agent_type: AgentType,
    pub environment_mode: EnvironmentMode,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub agent_project_id: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default)]
    pub workspace_path: String,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub created_at: Timestamp,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub updated_at: Timestamp,
}

impl WorkspaceTarget {
    pub fn new(
        project_id: impl Into<String>,
        label: impl Into<String>,
        agent_type: AgentType,
        environment_mode: EnvironmentMode,
    ) -> Self {
        let now = TetherTime::now();
        Self {
            id: new_uuid(),
            project_id: project_id.into(),
            label: label.into(),
            agent_type,
            environment_mode,
            ssh_host: None,
            agent_project_id: None,
            environment_id: None,
            workspace_path: String::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TodoTask {
    #[serde(default = "new_uuid")]
    pub id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub milestones: String,
    #[serde(default, with = "serde_opt_timestamp")]
    pub milestones_updated_at: Option<Timestamp>,
    #[serde(default = "default_task_status")]
    pub status: TaskStatus,
    #[serde(default = "default_task_priority")]
    pub priority: TaskPriority,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, with = "serde_opt_timestamp")]
    pub due_at: Option<Timestamp>,
    #[serde(default)]
    pub checklist: Vec<ChecklistItem>,
    #[serde(default)]
    pub post_actions: PostActions,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub created_at: Timestamp,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub updated_at: Timestamp,
    #[serde(default, with = "serde_opt_timestamp")]
    pub completed_at: Option<Timestamp>,
    #[serde(default, with = "serde_opt_timestamp")]
    pub archived_at: Option<Timestamp>,
}

fn default_task_status() -> TaskStatus {
    TaskStatus::Backlog
}

fn default_task_priority() -> TaskPriority {
    TaskPriority::P2
}

impl TodoTask {
    pub fn new(title: impl Into<String>) -> Self {
        let now = TetherTime::now();
        Self {
            id: new_uuid(),
            project_id: None,
            parent_task_id: None,
            title: title.into(),
            description: String::new(),
            milestones: String::new(),
            milestones_updated_at: None,
            status: TaskStatus::Backlog,
            priority: TaskPriority::P2,
            tags: Vec::new(),
            due_at: None,
            checklist: Vec::new(),
            post_actions: PostActions::default(),
            created_at: now,
            updated_at: now,
            completed_at: None,
            archived_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskSessionBinding {
    pub task_id: String,
    pub session_id: String,
    #[serde(default)]
    pub state_override: Option<SessionState>,
    #[serde(default)]
    pub hint_override: Option<String>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub created_at: Timestamp,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentSession {
    #[serde(default = "new_uuid")]
    pub id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_ids: Vec<String>,
    #[serde(default)]
    pub task_bindings: Vec<TaskSessionBinding>,
    #[serde(default)]
    pub target_id: Option<String>,
    pub agent_type: AgentType,
    pub external_session_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_session_state")]
    pub state: SessionState,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default)]
    pub extracted_urls: Vec<String>,
    #[serde(default)]
    pub last_hint: String,
    #[serde(default)]
    pub environment_mode: Option<EnvironmentMode>,
    #[serde(default)]
    pub ssh_host: Option<String>,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub last_active_at: Timestamp,
    #[serde(default)]
    pub last_event_seq: Option<i64>,
    #[serde(default, with = "serde_opt_timestamp")]
    pub last_event_ts: Option<Timestamp>,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub created_at: Timestamp,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub updated_at: Timestamp,
}

fn default_session_state() -> SessionState {
    SessionState::Queued
}

impl AgentSession {
    pub fn new(agent_type: AgentType, external_session_id: impl Into<String>) -> Self {
        let now = TetherTime::now();
        Self {
            id: new_uuid(),
            task_id: None,
            task_ids: Vec::new(),
            task_bindings: Vec::new(),
            target_id: None,
            agent_type,
            external_session_id: external_session_id.into(),
            label: String::new(),
            state: SessionState::Queued,
            ignored: false,
            extracted_urls: Vec::new(),
            last_hint: String::new(),
            environment_mode: None,
            ssh_host: None,
            workspace_path: None,
            environment_id: None,
            last_active_at: now,
            last_event_seq: None,
            last_event_ts: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn has_any_binding(&self) -> bool {
        !self.task_ids.is_empty() || !self.task_bindings.is_empty() || self.task_id.is_some()
    }

    pub fn is_bound_to(&self, task_id: &str) -> bool {
        self.task_id.as_deref() == Some(task_id)
            || self.task_ids.iter().any(|id| id == task_id)
            || self.task_bindings.iter().any(|b| b.task_id == task_id)
    }

    pub fn effective_state_for_task(&self, task_id: &str) -> SessionState {
        self.task_bindings
            .iter()
            .find(|b| b.task_id == task_id)
            .and_then(|b| b.state_override)
            .unwrap_or(self.state)
    }

    pub fn effective_hint_for_task(&self, task_id: &str) -> &str {
        self.task_bindings
            .iter()
            .find(|b| b.task_id == task_id)
            .and_then(|b| b.hint_override.as_deref())
            .filter(|h| !h.is_empty())
            .unwrap_or(&self.last_hint)
    }

    pub fn is_ignored_for_task(&self, task_id: &str) -> bool {
        self.task_bindings
            .iter()
            .find(|b| b.task_id == task_id)
            .map(|b| b.ignored)
            .unwrap_or(self.ignored)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HandoffRule {
    #[serde(default = "new_uuid")]
    pub id: String,
    pub scope: HandoffScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    pub trigger_event: HandoffTrigger,
    #[serde(default)]
    pub conditions: HandoffConditions,
    #[serde(default)]
    pub actions: Vec<HandoffAction>,
    #[serde(default = "default_enabled_true")]
    pub enabled: bool,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub created_at: Timestamp,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub updated_at: Timestamp,
}

fn default_enabled_true() -> bool {
    true
}

impl HandoffRule {
    pub fn new(scope: HandoffScope, scope_id: Option<String>, trigger_event: HandoffTrigger) -> Self {
        let now = TetherTime::now();
        Self {
            id: new_uuid(),
            scope,
            scope_id,
            trigger_event,
            conditions: HandoffConditions::default(),
            actions: Vec::new(),
            enabled: true,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn default_global_rules(now: Timestamp) -> Vec<Self> {
        let ts = TetherTime::truncate_ms(now);
        vec![
            HandoffRule {
                id: new_uuid(),
                scope: HandoffScope::Global,
                scope_id: None,
                trigger_event: HandoffTrigger::OnWaitingInput,
                conditions: HandoffConditions::new(true, true),
                actions: vec![HandoffAction::Notify {
                    mode: NotifyMode::Persistent,
                    sound: true,
                }],
                enabled: true,
                created_at: ts,
                updated_at: ts,
            },
            HandoffRule {
                id: new_uuid(),
                scope: HandoffScope::Global,
                scope_id: None,
                trigger_event: HandoffTrigger::OnSessionFailed,
                conditions: HandoffConditions::new(true, false),
                actions: vec![HandoffAction::Notify {
                    mode: NotifyMode::Persistent,
                    sound: true,
                }],
                enabled: true,
                created_at: ts,
                updated_at: ts,
            },
            HandoffRule {
                id: new_uuid(),
                scope: HandoffScope::Global,
                scope_id: None,
                trigger_event: HandoffTrigger::OnTurnDone,
                conditions: HandoffConditions::new(true, true),
                actions: vec![HandoffAction::OpenExtractedUrl {
                    trigger_mode: UrlTriggerMode::ClickToOpen,
                }],
                enabled: true,
                created_at: ts,
                updated_at: ts,
            },
            HandoffRule {
                id: new_uuid(),
                scope: HandoffScope::Global,
                scope_id: None,
                trigger_event: HandoffTrigger::OnAllSessionsDone,
                conditions: HandoffConditions::new(true, true),
                actions: vec![
                    HandoffAction::OpenUrl,
                    HandoffAction::OpenExtractedUrl {
                        trigger_mode: UrlTriggerMode::ClickToOpen,
                    },
                ],
                enabled: true,
                created_at: ts,
                updated_at: ts,
            },
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EventLog {
    #[serde(default = "new_uuid")]
    pub id: String,
    pub source: String,
    #[serde(default)]
    pub agent_type: Option<AgentType>,
    #[serde(default)]
    pub external_session_id: Option<String>,
    pub event_type: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_payload_json")]
    pub payload_json: String,
    #[serde(default = "TetherTime::now", with = "serde_timestamp")]
    pub received_at: Timestamp,
    #[serde(default = "default_enabled_true")]
    pub processed_ok: bool,
    #[serde(default)]
    pub error_message: Option<String>,
}

fn default_payload_json() -> String {
    "{}".to_string()
}

impl EventLog {
    pub fn new(source: impl Into<String>, event_type: impl Into<String>) -> Self {
        Self {
            id: new_uuid(),
            source: source.into(),
            agent_type: None,
            external_session_id: None,
            event_type: event_type.into(),
            idempotency_key: None,
            payload_json: "{}".to_string(),
            received_at: TetherTime::now(),
            processed_ok: true,
            error_message: None,
        }
    }
}
