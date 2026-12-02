use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentType {
    Antigravity,
    Codex,
}

impl AgentType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "antigravity" => Some(Self::Antigravity),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

impl fmt::Display for AgentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EnvironmentMode {
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "client_ssh")]
    ClientSsh,
}

impl EnvironmentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::ClientSsh => "client_ssh",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "client_ssh" => Some(Self::ClientSsh),
            _ => None,
        }
    }
}

impl fmt::Display for EnvironmentMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskPriority {
    P0,
    P1,
    P2,
    P3,
}

impl TaskPriority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::P0 => "p0",
            Self::P1 => "p1",
            Self::P2 => "p2",
            Self::P3 => "p3",
        }
    }

    pub fn sort_rank(self) -> u8 {
        match self {
            Self::P0 => 0,
            Self::P1 => 1,
            Self::P2 => 2,
            Self::P3 => 3,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "p0" => Some(Self::P0),
            "p1" => Some(Self::P1),
            "p2" => Some(Self::P2),
            "p3" => Some(Self::P3),
            _ => None,
        }
    }
}

impl Ord for TaskPriority {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.sort_rank().cmp(&other.sort_rank())
    }
}

impl PartialOrd for TaskPriority {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<'de> Deserialize<'de> for TaskPriority {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| serde::de::Error::custom(format!("Invalid priority: {raw}")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Backlog,
    InProgress,
    Attention,
    Blocked,
    InReview,
    Done,
    Archived,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::InProgress => "in_progress",
            Self::Attention => "attention",
            Self::Blocked => "blocked",
            Self::InReview => "in_review",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Archived)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "backlog" => Some(Self::Backlog),
            "in_progress" => Some(Self::InProgress),
            "attention" => Some(Self::Attention),
            "blocked" => Some(Self::Blocked),
            "in_review" => Some(Self::InReview),
            "done" => Some(Self::Done),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Queued,
    Running,
    WaitingInput,
    Blocked,
    TurnDone,
    Failed,
    Closed,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingInput => "waiting_input",
            Self::Blocked => "blocked",
            Self::TurnDone => "turn_done",
            Self::Failed => "failed",
            Self::Closed => "closed",
        }
    }

    pub fn is_blocker(self) -> bool {
        matches!(self, Self::WaitingInput | Self::Failed)
    }

    pub fn is_active_work(self) -> bool {
        matches!(self, Self::Running | Self::Queued)
    }

    pub fn is_blocked(self) -> bool {
        matches!(self, Self::Blocked)
    }

    pub fn is_completed_turn(self) -> bool {
        matches!(self, Self::TurnDone | Self::Closed)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "waiting_input" => Some(Self::WaitingInput),
            "blocked" => Some(Self::Blocked),
            "turn_done" => Some(Self::TurnDone),
            "failed" => Some(Self::Failed),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffScope {
    Global,
    Project,
    Task,
    Session,
}

impl HandoffScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
            Self::Task => "task",
            Self::Session => "session",
        }
    }

    pub fn precedence_rank(self) -> u8 {
        match self {
            Self::Global => 0,
            Self::Project => 1,
            Self::Task => 2,
            Self::Session => 3,
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "global" => Some(Self::Global),
            "project" => Some(Self::Project),
            "task" => Some(Self::Task),
            "session" => Some(Self::Session),
            _ => None,
        }
    }
}

impl Ord for HandoffScope {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.precedence_rank().cmp(&other.precedence_rank())
    }
}

impl PartialOrd for HandoffScope {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffTrigger {
    OnWaitingInput,
    OnTurnDone,
    OnAllSessionsDone,
    OnSessionFailed,
}

impl HandoffTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OnWaitingInput => "on_waiting_input",
            Self::OnTurnDone => "on_turn_done",
            Self::OnAllSessionsDone => "on_all_sessions_done",
            Self::OnSessionFailed => "on_session_failed",
        }
    }

    pub fn from_alias(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "on_waiting_input" | "waiting_input" => Some(Self::OnWaitingInput),
            "on_turn_done" | "turn_done" => Some(Self::OnTurnDone),
            "on_all_sessions_done" | "all_done" | "all_sessions_done" => {
                Some(Self::OnAllSessionsDone)
            }
            "on_session_failed" | "failed" | "session_failed" => Some(Self::OnSessionFailed),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for HandoffTrigger {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::from_alias(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("Invalid trigger: {raw}")))
    }
}
