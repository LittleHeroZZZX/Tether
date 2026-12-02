use crate::domain::*;

pub struct TodoStateAggregator;

impl TodoStateAggregator {
    /// Computes the Layer 2 TODO attention status from its current status and attached sessions.
    /// Precedence (when non-terminal):
    /// 1. Empty non-ignored sessions -> Backlog
    /// 2. Any non-ignored session in WaitingInput or Failed -> Attention
    /// 3. Any non-ignored session in Running or Queued -> InProgress
    /// 4. Any non-ignored session in Blocked -> Blocked
    /// 5. All non-ignored sessions in TurnDone or Closed -> InReview
    ///    Terminal states (Done, Archived) are sticky and never reverted by passive session updates.
    pub fn compute_task_status(
        current_status: TaskStatus,
        sessions: &[AgentSession],
    ) -> TaskStatus {
        if current_status.is_terminal() {
            return current_status;
        }
        let active: Vec<&AgentSession> = sessions.iter().filter(|s| !s.ignored).collect();
        if active.is_empty() {
            return TaskStatus::Backlog;
        }
        if active.iter().any(|s| s.state.is_blocker()) {
            return TaskStatus::Attention;
        }
        if active.iter().any(|s| s.state.is_active_work()) {
            return TaskStatus::InProgress;
        }
        if active.iter().any(|s| s.state.is_blocked()) {
            return TaskStatus::Blocked;
        }
        TaskStatus::InReview
    }
}
