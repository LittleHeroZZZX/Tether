use crate::domain::*;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionActor {
    Human,
    Agent,
    System,
}

impl ActionActor {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "human" => Some(Self::Human),
            "agent" => Some(Self::Agent),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum StateMachineError {
    #[error("Human-only Done enforcement: agents and hooks cannot mark a task done.")]
    HumanOnlyDoneRequired,
    #[error("This lifecycle action requires explicit human confirmation.")]
    HumanOnlyActionRequired,
    #[error("Cannot dispatch a new session onto an archived task.")]
    CannotDispatchToArchivedTask,
    #[error("Invalid agent-reported state '{0}'. Allowed: running, waiting_input, blocked, turn_done, failed.")]
    InvalidAgentReportedState(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStateEvent {
    pub agent_type: AgentType,
    pub external_session_id: String,
    pub target_state: SessionState,
    pub target_task_id: Option<String>,
    pub preserve_blocked: bool,
    pub preserve_existing_hint_on_same_state: bool,
    pub label: Option<String>,
    pub hint: Option<String>,
    pub extracted_urls: Vec<String>,
    pub turn_done_output_text: Option<String>,
    pub environment_mode: Option<EnvironmentMode>,
    pub ssh_host: Option<String>,
    pub workspace_path: Option<String>,
    pub event_seq: Option<i64>,
    pub event_ts: Option<Timestamp>,
    pub event_id: Option<String>,
    pub idempotency_key: Option<String>,
    pub payload_json: String,
    pub now: Timestamp,
}

impl SessionStateEvent {
    pub fn new(
        agent_type: AgentType,
        external_session_id: impl Into<String>,
        target_state: SessionState,
    ) -> Self {
        Self {
            agent_type,
            external_session_id: external_session_id.into(),
            target_state,
            target_task_id: None,
            preserve_blocked: false,
            preserve_existing_hint_on_same_state: false,
            label: None,
            hint: None,
            extracted_urls: Vec::new(),
            turn_done_output_text: None,
            environment_mode: None,
            ssh_host: None,
            workspace_path: None,
            event_seq: None,
            event_ts: None,
            event_id: None,
            idempotency_key: None,
            payload_json: "{}".to_string(),
            now: TetherTime::now(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionTransitionOutcome {
    Applied,
    CreatedStub,
    MetadataMerged,
    StaleIgnored,
    DuplicateIgnored,
}

impl SessionTransitionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::CreatedStub => "created_stub",
            Self::MetadataMerged => "metadata_merged",
            Self::StaleIgnored => "stale_ignored",
            Self::DuplicateIgnored => "duplicate_ignored",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTransitionResult {
    pub outcome: SessionTransitionOutcome,
    pub session: AgentSession,
    pub previous_task_status: Option<TaskStatus>,
    pub updated_task: Option<TodoTask>,
    pub updated_tasks: Vec<TodoTask>,
    pub fired_triggers: Vec<HandoffTrigger>,
    pub task_triggers: Vec<(TodoTask, Vec<HandoffTrigger>)>,
}
