use crate::domain::*;
use crate::handoff::text_sanitizer::extract_human_text;
use crate::handoff::url_extractor::UrlExtractor;
use crate::state_machine::aggregator::TodoStateAggregator;
use crate::state_machine::types::*;
use std::collections::HashSet;

pub struct SessionStateMachine;

impl SessionStateMachine {
    pub const MAX_LAST_HINT_LENGTH: usize = 512;

    pub fn bounded_hint(raw: Option<&str>) -> Option<String> {
        let cleaned = extract_human_text(raw?);
        if cleaned.is_empty() {
            return None;
        }
        Some(cleaned.chars().take(Self::MAX_LAST_HINT_LENGTH).collect())
    }

    pub fn apply_session_event(
        event: &SessionStateEvent,
        existing_session: Option<&AgentSession>,
        bound_task: Option<&TodoTask>,
        task_sessions: &[AgentSession],
        seen_event_ids: &HashSet<String>,
        seen_idempotency_keys: &HashSet<String>,
    ) -> SessionTransitionResult {
        let now = TetherTime::truncate_ms(event.now);
        let is_dup_event_id = event
            .event_id
            .as_deref()
            .is_some_and(|id| seen_event_ids.contains(id));
        let is_dup_idem_key = event
            .idempotency_key
            .as_deref()
            .is_some_and(|k| seen_idempotency_keys.contains(k) || seen_event_ids.contains(k));

        if is_dup_event_id || is_dup_idem_key {
            let fallback = existing_session.cloned().unwrap_or_else(|| {
                let mut s = AgentSession::new(event.agent_type, &event.external_session_id);
                s.task_id = bound_task.map(|t| t.id.clone());
                s.state = event.target_state;
                s.environment_mode = event.environment_mode;
                s.ssh_host = event.ssh_host.clone();
                s.workspace_path = event.workspace_path.clone();
                s.last_active_at = now;
                s.last_event_seq = event.event_seq;
                s.last_event_ts = event.event_ts;
                s.created_at = now;
                s.updated_at = now;
                s
            });
            return SessionTransitionResult {
                outcome: SessionTransitionOutcome::DuplicateIgnored,
                session: fallback,
                previous_task_status: bound_task.map(|t| t.status),
                updated_task: bound_task.cloned(),
                updated_tasks: bound_task.cloned().into_iter().collect(),
                fired_triggers: Vec::new(),
                task_triggers: Vec::new(),
            };
        }

        // 1. Out-of-order stale guard (E4)
        if let Some(existing) = existing_session {
            let mut strictly_newer_by_seq = false;
            if let (Some(incoming_seq), Some(last_seq)) = (event.event_seq, existing.last_event_seq) {
                if incoming_seq < last_seq {
                    return SessionTransitionResult {
                        outcome: SessionTransitionOutcome::StaleIgnored,
                        session: existing.clone(),
                        previous_task_status: bound_task.map(|t| t.status),
                        updated_task: bound_task.cloned(),
                        updated_tasks: bound_task.cloned().into_iter().collect(),
                        fired_triggers: Vec::new(),
                        task_triggers: Vec::new(),
                    };
                }
                strictly_newer_by_seq = incoming_seq > last_seq;
            }
            if !strictly_newer_by_seq {
                if let (Some(incoming_ts), Some(last_ts)) = (event.event_ts, existing.last_event_ts) {
                    if incoming_ts < last_ts {
                        return SessionTransitionResult {
                            outcome: SessionTransitionOutcome::StaleIgnored,
                            session: existing.clone(),
                            previous_task_status: bound_task.map(|t| t.status),
                            updated_task: bound_task.cloned(),
                            updated_tasks: bound_task.cloned().into_iter().collect(),
                            fired_triggers: Vec::new(),
                            task_triggers: Vec::new(),
                        };
                    }
                }
            }
        }

        // Collect Track A (explicit URLs) + Track B (TurnDone text extraction)
        let mut candidate_urls = UrlExtractor::validate_explicit_urls(&event.extracted_urls);
        if event.target_state == SessionState::TurnDone {
            if let Some(output) = event.turn_done_output_text.as_deref().filter(|s| !s.is_empty()) {
                let extracted = UrlExtractor::extract_urls(output);
                candidate_urls = UrlExtractor::merge_and_deduplicate(&[&candidate_urls, &extracted]);
            }
        }

        let normalized_hint = Self::bounded_hint(event.hint.as_deref()).or_else(|| {
            if event.target_state == SessionState::TurnDone {
                Self::bounded_hint(event.turn_done_output_text.as_deref())
            } else {
                None
            }
        });
        let trimmed_label = event
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>());
        let trimmed_ssh = event
            .ssh_host
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let trimmed_ws = event
            .workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        // 2. Duplicate / metadata-merge guard when state is unchanged OR blocked is preserved
        if let Some(existing_ref) = existing_session {
            let blocked_preserved = existing_ref.state == SessionState::Blocked
                && event.preserve_blocked
                && matches!(event.target_state, SessionState::TurnDone | SessionState::Running);
            if existing_ref.state == event.target_state || blocked_preserved {
                let mut existing = existing_ref.clone();
                let merged_urls =
                    UrlExtractor::merge_and_deduplicate(&[&existing.extracted_urls, &candidate_urls]);
                let has_new_urls = merged_urls != existing.extracted_urls;
                let preserve_existing_hint =
                    event.preserve_existing_hint_on_same_state && !existing.last_hint.is_empty();
                let has_new_hint = !blocked_preserved
                    && !preserve_existing_hint
                    && normalized_hint
                        .as_deref()
                        .is_some_and(|h| !h.is_empty() && h != existing.last_hint);
                let has_new_label = trimmed_label
                    .as_deref()
                    .is_some_and(|l| l != existing.label);
                let has_new_env_mode = event.environment_mode.is_some()
                    && event.environment_mode != existing.environment_mode;
                let has_new_ssh = trimmed_ssh.is_some() && trimmed_ssh != existing.ssh_host;
                let has_new_ws = trimmed_ws.is_some() && trimmed_ws != existing.workspace_path;
                let has_newer_seq = match (event.event_seq, existing.last_event_seq) {
                    (Some(seq), Some(last)) => seq > last,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                let has_newer_ts = match (event.event_ts, existing.last_event_ts) {
                    (Some(ts), Some(last)) => ts > last,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                let equal_or_older_seq_block = match (event.event_seq, existing.last_event_seq) {
                    (Some(seq), Some(last)) if seq <= last => {
                        !matches!((event.event_ts, existing.last_event_ts), (Some(ts), Some(lts)) if ts > lts)
                    }
                    _ => false,
                };

                if !equal_or_older_seq_block
                    && (has_new_urls
                        || has_new_hint
                        || has_new_label
                        || has_newer_ts
                        || has_newer_seq
                        || has_new_env_mode
                        || has_new_ssh
                        || has_new_ws)
                {
                    existing.extracted_urls = merged_urls;
                    if has_new_hint {
                        if let Some(h) = normalized_hint {
                            existing.last_hint = h;
                        }
                    } else if blocked_preserved && existing.last_hint.is_empty() {
                        if let Some(h) = normalized_hint.filter(|s| !s.is_empty()) {
                            existing.last_hint = h;
                        }
                    }
                    if has_new_label {
                        if let Some(l) = trimmed_label {
                            existing.label = l;
                        }
                    }
                    if let Some(mode) = event.environment_mode {
                        existing.environment_mode = Some(mode);
                    }
                    if let Some(ssh) = trimmed_ssh {
                        existing.ssh_host = Some(ssh);
                    }
                    if let Some(ws) = trimmed_ws {
                        existing.workspace_path = Some(ws);
                    }
                    if has_newer_seq {
                        existing.last_event_seq = event.event_seq;
                    }
                    if has_newer_ts {
                        existing.last_event_ts = event.event_ts;
                    }
                    existing.last_active_at = now;
                    existing.updated_at = now;

                    return SessionTransitionResult {
                        outcome: SessionTransitionOutcome::MetadataMerged,
                        session: existing,
                        previous_task_status: bound_task.map(|t| t.status),
                        updated_task: bound_task.cloned(),
                        updated_tasks: bound_task.cloned().into_iter().collect(),
                        fired_triggers: Vec::new(),
                        task_triggers: Vec::new(),
                    };
                }

                return SessionTransitionResult {
                    outcome: SessionTransitionOutcome::DuplicateIgnored,
                    session: existing,
                    previous_task_status: bound_task.map(|t| t.status),
                    updated_task: bound_task.cloned(),
                    updated_tasks: bound_task.cloned().into_iter().collect(),
                    fired_triggers: Vec::new(),
                    task_triggers: Vec::new(),
                };
            }
        }

        // 3. Apply state transition or create stub
        let (outcome, updated_session) = if let Some(existing_ref) = existing_session {
            let mut existing = existing_ref.clone();
            existing.state = event.target_state;
            existing.extracted_urls =
                UrlExtractor::merge_and_deduplicate(&[&existing.extracted_urls, &candidate_urls]);
            if let Some(h) = normalized_hint.filter(|s| !s.is_empty()) {
                existing.last_hint = h;
            }
            if let Some(l) = trimmed_label {
                existing.label = l;
            }
            if let Some(mode) = event.environment_mode {
                existing.environment_mode = Some(mode);
            }
            if let Some(ssh) = trimmed_ssh {
                existing.ssh_host = Some(ssh);
            }
            if let Some(ws) = trimmed_ws {
                existing.workspace_path = Some(ws);
            }
            if let Some(seq) = event.event_seq {
                existing.last_event_seq = Some(seq);
            }
            if let Some(ts) = event.event_ts {
                existing.last_event_ts = Some(ts);
            }
            existing.last_active_at = now;
            existing.updated_at = now;
            (SessionTransitionOutcome::Applied, existing)
        } else {
            let mut s = AgentSession::new(event.agent_type, &event.external_session_id);
            s.task_id = bound_task.map(|t| t.id.clone());
            s.state = event.target_state;
            s.extracted_urls = candidate_urls;
            s.last_hint = normalized_hint.unwrap_or_default();
            if let Some(l) = trimmed_label {
                s.label = l;
            }
            s.environment_mode = event.environment_mode;
            s.ssh_host = trimmed_ssh;
            s.workspace_path = trimmed_ws;
            s.last_active_at = now;
            s.last_event_seq = event.event_seq;
            s.last_event_ts = event.event_ts;
            s.created_at = now;
            s.updated_at = now;
            (SessionTransitionOutcome::CreatedStub, s)
        };

        // 4. Recompute Layer 2 TodoTask status
        let previous_task_status = bound_task.map(|t| t.status);
        let updated_task = bound_task.map(|task_ref| {
            let mut task = task_ref.clone();
            let mut merged_sessions: Vec<AgentSession> = task_sessions
                .iter()
                .filter(|s| {
                    s.id != updated_session.id
                        && !(s.agent_type == updated_session.agent_type
                            && s.external_session_id == updated_session.external_session_id)
                })
                .cloned()
                .collect();
            merged_sessions.push(updated_session.clone());
            let next_status =
                TodoStateAggregator::compute_task_status(task.status, &merged_sessions);
            if next_status != task.status {
                task.status = next_status;
                task.updated_at = now;
            }
            task
        });

        // 5. Compute Handoff triggers
        let mut fired_triggers = Vec::new();
        let is_parent_terminal = updated_task
            .as_ref()
            .is_some_and(|t| t.status.is_terminal());
        if !updated_session.ignored && !is_parent_terminal {
            match updated_session.state {
                SessionState::WaitingInput => fired_triggers.push(HandoffTrigger::OnWaitingInput),
                SessionState::Failed => fired_triggers.push(HandoffTrigger::OnSessionFailed),
                SessionState::TurnDone => fired_triggers.push(HandoffTrigger::OnTurnDone),
                SessionState::Queued
                | SessionState::Running
                | SessionState::Blocked
                | SessionState::Closed => {}
            }
            if let (Some(prev), Some(next)) =
                (previous_task_status, updated_task.as_ref().map(|t| t.status))
            {
                if !prev.is_terminal() && prev != TaskStatus::InReview && next == TaskStatus::InReview {
                    fired_triggers.push(HandoffTrigger::OnAllSessionsDone);
                }
            }
        }

        let task_triggers = match (&updated_task, fired_triggers.is_empty()) {
            (Some(t), false) => vec![(t.clone(), fired_triggers.clone())],
            _ => Vec::new(),
        };
        let updated_tasks = updated_task.clone().into_iter().collect();

        SessionTransitionResult {
            outcome,
            session: updated_session,
            previous_task_status,
            updated_task,
            updated_tasks,
            fired_triggers,
            task_triggers,
        }
    }

    pub fn triggers_for_task_transition(
        session_state: SessionState,
        session_ignored: bool,
        prev_status: TaskStatus,
        next_status: TaskStatus,
    ) -> Vec<HandoffTrigger> {
        let mut triggers = Vec::new();
        if session_ignored || next_status.is_terminal() {
            return triggers;
        }
        match session_state {
            SessionState::WaitingInput => triggers.push(HandoffTrigger::OnWaitingInput),
            SessionState::Failed => triggers.push(HandoffTrigger::OnSessionFailed),
            SessionState::TurnDone => triggers.push(HandoffTrigger::OnTurnDone),
            SessionState::Queued
            | SessionState::Running
            | SessionState::Blocked
            | SessionState::Closed => {}
        }
        if !prev_status.is_terminal()
            && prev_status != TaskStatus::InReview
            && next_status == TaskStatus::InReview
        {
            triggers.push(HandoffTrigger::OnAllSessionsDone);
        }
        triggers
    }

    pub fn recompute_after_session_mutation(
        task: &TodoTask,
        sessions: &[AgentSession],
        now: Timestamp,
    ) -> (TodoTask, Vec<HandoffTrigger>) {
        let ts = TetherTime::truncate_ms(now);
        let mut updated = task.clone();
        let prev = task.status;
        let next = TodoStateAggregator::compute_task_status(prev, sessions);
        if next != prev {
            updated.status = next;
            updated.updated_at = ts;
        }
        let mut triggers = Vec::new();
        if !prev.is_terminal() && prev != TaskStatus::InReview && next == TaskStatus::InReview {
            triggers.push(HandoffTrigger::OnAllSessionsDone);
        }
        (updated, triggers)
    }

    pub fn validate_agent_reported_session_state(raw: &str) -> Result<SessionState, StateMachineError> {
        let normalized = raw.trim().to_ascii_lowercase();
        if normalized == TaskStatus::Done.as_str() {
            return Err(StateMachineError::HumanOnlyDoneRequired);
        }
        match SessionState::parse(&normalized) {
            Some(
                s @ (SessionState::Running
                | SessionState::WaitingInput
                | SessionState::Blocked
                | SessionState::TurnDone
                | SessionState::Failed),
            ) => Ok(s),
            _ => Err(StateMachineError::InvalidAgentReportedState(raw.to_string())),
        }
    }

    pub fn mark_done(
        task: &TodoTask,
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StateMachineError> {
        if actor != ActionActor::Human {
            return Err(StateMachineError::HumanOnlyDoneRequired);
        }
        let ts = TetherTime::truncate_ms(now);
        let mut updated = task.clone();
        updated.status = TaskStatus::Done;
        updated.completed_at = Some(ts);
        updated.updated_at = ts;
        Ok(updated)
    }

    pub fn archive_task(
        task: &TodoTask,
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StateMachineError> {
        if actor != ActionActor::Human {
            return Err(StateMachineError::HumanOnlyActionRequired);
        }
        let ts = TetherTime::truncate_ms(now);
        let mut updated = task.clone();
        updated.status = TaskStatus::Archived;
        updated.archived_at = Some(ts);
        updated.updated_at = ts;
        Ok(updated)
    }

    pub fn reopen_task(
        task: &TodoTask,
        sessions: &[AgentSession],
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StateMachineError> {
        if actor != ActionActor::Human {
            return Err(StateMachineError::HumanOnlyActionRequired);
        }
        let ts = TetherTime::truncate_ms(now);
        let mut updated = task.clone();
        updated.completed_at = None;
        updated.archived_at = None;
        updated.status = TodoStateAggregator::compute_task_status(TaskStatus::Backlog, sessions);
        updated.updated_at = ts;
        Ok(updated)
    }

    pub fn prepare_task_for_human_dispatch(
        task: &TodoTask,
        new_session: &AgentSession,
        existing_sessions: &[AgentSession],
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StateMachineError> {
        if actor != ActionActor::Human {
            return Err(StateMachineError::HumanOnlyActionRequired);
        }
        if task.status == TaskStatus::Archived {
            return Err(StateMachineError::CannotDispatchToArchivedTask);
        }
        let ts = TetherTime::truncate_ms(now);
        let mut updated = task.clone();
        let base_status = if updated.status == TaskStatus::Done {
            updated.completed_at = None;
            TaskStatus::Backlog
        } else {
            updated.status
        };
        let mut combined: Vec<AgentSession> = existing_sessions
            .iter()
            .filter(|s| s.id != new_session.id)
            .cloned()
            .collect();
        combined.push(new_session.clone());
        updated.status = TodoStateAggregator::compute_task_status(base_status, &combined);
        updated.updated_at = ts;
        Ok(updated)
    }
}
