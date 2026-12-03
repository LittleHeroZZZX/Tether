use crate::adapters::types::DiscoveredTarget;
use crate::domain::*;
use crate::handoff::url_extractor::UrlExtractor;
use crate::state_machine::*;
use crate::storage::database::SqliteDatabase;
use crate::storage::migrator::StorageError;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUpsertResult {
    pub session: AgentSession,
    pub previous_task: Option<TodoTask>,
    pub previous_task_fired_triggers: Vec<HandoffTrigger>,
    pub target_task: Option<TodoTask>,
    pub target_task_fired_triggers: Vec<HandoffTrigger>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachWildSessionResult {
    pub session: AgentSession,
    pub task: TodoTask,
    pub created_task: bool,
    pub fired_triggers: Vec<HandoffTrigger>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportTargetsResult {
    pub projects: Vec<Project>,
    pub targets: Vec<WorkspaceTarget>,
    pub created_project_count: usize,
    pub created_target_count: usize,
}

#[derive(Clone)]
pub struct TetherStore {
    pub database: Arc<SqliteDatabase>,
}

impl TetherStore {
    pub fn open(path: Option<&str>) -> Result<Self, StorageError> {
        let db = SqliteDatabase::open(path)?;
        Ok(Self {
            database: Arc::new(db),
        })
    }

    pub fn open_with_env(
        path: Option<&str>,
        env: &HashMap<String, String>,
    ) -> Result<Self, StorageError> {
        let db = SqliteDatabase::open_with_env(
            path,
            env,
            &crate::storage::migrator::DatabaseMigrator::default_migrations(),
        )?;
        Ok(Self {
            database: Arc::new(db),
        })
    }

    pub fn from_database(database: Arc<SqliteDatabase>) -> Self {
        Self { database }
    }

    // MARK: - App Settings

    pub const SETTING_AI_NOTIFICATION_SUMMARY: &'static str = "ai_notification_summary";

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        self.database.with_conn(|conn| {
            let val = conn
                .query_row(
                    "SELECT value FROM app_settings WHERE key = ?1;",
                    params![key],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            Ok(val)
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let now = TetherTime::format_iso8601(TetherTime::now());
        self.database.with_conn(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at;",
                params![key, value, now],
            )?;
            Ok(())
        })
    }

    pub fn is_ai_notification_summary_enabled(&self) -> bool {
        match self.get_setting(Self::SETTING_AI_NOTIFICATION_SUMMARY) {
            Ok(Some(v)) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off" | "no"),
            _ => true,
        }
    }

    pub fn set_ai_notification_summary_enabled(&self, enabled: bool) -> Result<bool, StorageError> {
        self.set_setting(
            Self::SETTING_AI_NOTIFICATION_SUMMARY,
            if enabled { "true" } else { "false" },
        )?;
        Ok(enabled)
    }

    // MARK: - Projects

    pub fn create_project(&self, project: &Project) -> Result<Project, StorageError> {
        self.database.with_conn(|conn| create_project_on(conn, project))
    }

    pub fn get_project(&self, id: &str) -> Result<Option<Project>, StorageError> {
        self.database.with_conn(|conn| get_project_on(conn, id))
    }

    pub fn list_projects(&self, pinned_first: bool) -> Result<Vec<Project>, StorageError> {
        self.database
            .with_conn(|conn| list_projects_on(conn, pinned_first))
    }

    pub fn update_project(&self, project: &Project) -> Result<Project, StorageError> {
        self.database
            .in_transaction(|tx| update_project_on(tx, project))
    }

    pub fn delete_project(&self, id: &str) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            tx.execute(
                "DELETE FROM handoff_rules WHERE scope = 'project' AND scope_id = ?1;",
                params![id],
            )?;
            tx.execute("DELETE FROM projects WHERE id = ?1;", params![id])?;
            Ok(())
        })
    }

    // MARK: - WorkspaceTargets

    pub fn create_target(&self, target: &WorkspaceTarget) -> Result<WorkspaceTarget, StorageError> {
        self.database.with_conn(|conn| create_target_on(conn, target))
    }

    pub fn get_target(&self, id: &str) -> Result<Option<WorkspaceTarget>, StorageError> {
        self.database.with_conn(|conn| get_target_on(conn, id))
    }

    pub fn list_targets(&self, project_id: Option<&str>) -> Result<Vec<WorkspaceTarget>, StorageError> {
        self.database
            .with_conn(|conn| list_targets_on(conn, project_id))
    }

    pub fn update_target(&self, target: &WorkspaceTarget) -> Result<WorkspaceTarget, StorageError> {
        self.database
            .in_transaction(|tx| update_target_on(tx, target))
    }

    pub fn delete_target(&self, id: &str) -> Result<(), StorageError> {
        self.database.with_conn(|conn| {
            conn.execute("DELETE FROM workspace_targets WHERE id = ?1;", params![id])?;
            Ok(())
        })
    }

    // MARK: - TodoTasks

    pub fn create_task(&self, task: &TodoTask) -> Result<TodoTask, StorageError> {
        self.database.with_conn(|conn| create_task_on(conn, task))
    }

    pub fn get_task(&self, id: &str) -> Result<Option<TodoTask>, StorageError> {
        self.database.with_conn(|conn| get_task_on(conn, id))
    }

    pub fn list_tasks(
        &self,
        project_id: Option<&str>,
        inbox_only: bool,
        status: Option<TaskStatus>,
        include_archived: bool,
    ) -> Result<Vec<TodoTask>, StorageError> {
        self.database.with_conn(|conn| {
            let mut clauses: Vec<&'static str> = Vec::new();
            let mut bind_vals: Vec<String> = Vec::new();

            if inbox_only {
                clauses.push("project_id IS NULL");
            } else if let Some(pid) = project_id {
                clauses.push("project_id = ?");
                bind_vals.push(pid.to_string());
            }

            if let Some(st) = status {
                clauses.push("status = ?");
                bind_vals.push(st.as_str().to_string());
            } else if !include_archived {
                clauses.push("status != 'archived'");
            }

            let where_clause = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };
            let sql = format!(
                "SELECT id, project_id, title, description, status, priority, tags_json, due_at,
                        checklist_json, post_actions_json, created_at, updated_at, completed_at, archived_at,
                        parent_task_id, milestones, milestones_updated_at
                 FROM todo_tasks
                 {where_clause}
                 ORDER BY updated_at DESC, created_at DESC;"
            );
            let mut stmt = conn.prepare(&sql)?;
            let params_refs: Vec<&dyn rusqlite::ToSql> =
                bind_vals.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            let rows = stmt.query_map(params_refs.as_slice(), decode_task_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r??);
            }
            Ok(out)
        })
    }

    pub fn list_descendant_task_ids(&self, task_id: &str) -> Result<Vec<String>, StorageError> {
        self.database
            .with_conn(|conn| collect_descendant_task_ids_on(conn, task_id))
    }

    pub fn update_task(&self, task: &TodoTask) -> Result<TodoTask, StorageError> {
        let mut valid = task.validated()?;
        self.database.in_transaction(|tx| {
            let Some(existing) = get_task_on(tx, &valid.id)? else {
                return Err(StorageError::NotFound {
                    entity: "TodoTask",
                    id: valid.id.clone(),
                });
            };
            let project_changed = valid.project_id != existing.project_id;
            if let Some(ref pid) = valid.parent_task_id {
                let parent = validate_parent_task_on(tx, &valid.id, pid)?;
                if project_changed && parent.project_id != valid.project_id {
                    // Detach from parent in the old project when explicitly moved to another project
                    valid.parent_task_id = None;
                }
            }
            if valid.milestones != existing.milestones {
                valid.milestones_updated_at = if valid.milestones.trim().is_empty() {
                    None
                } else {
                    Some(TetherTime::truncate_ms(valid.updated_at))
                };
            }
            persist_task_on(tx, &valid)?;
            if project_changed {
                let descendants = collect_descendant_task_ids_on(tx, &valid.id)?;
                if !descendants.is_empty() {
                    let ts_str = TetherTime::format_iso8601(TetherTime::truncate_ms(valid.updated_at));
                    for child_id in descendants {
                        tx.execute(
                            "UPDATE todo_tasks SET project_id = ?1, updated_at = ?2 WHERE id = ?3;",
                            params![valid.project_id, ts_str, child_id],
                        )?;
                    }
                }
            }
            Ok(valid)
        })
    }

    pub fn update_task_milestones(
        &self,
        task_id: &str,
        milestones: &str,
        append: bool,
        now: Timestamp,
    ) -> Result<TodoTask, StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let mut task = get_task_on(tx, task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
            let incoming = milestones.trim();
            let next_milestones = if append {
                if incoming.is_empty() {
                    task.milestones.clone()
                } else if task.milestones.trim().is_empty() {
                    incoming.to_string()
                } else {
                    format!("{}\n\n{}", task.milestones.trim_end(), incoming)
                }
            } else {
                incoming.to_string()
            };
            if next_milestones != task.milestones {
                task.milestones = next_milestones;
                task.milestones_updated_at = if task.milestones.is_empty() {
                    None
                } else {
                    Some(ts)
                };
                task.updated_at = ts;
                let valid = task.validated()?;
                persist_task_on(tx, &valid)?;
                Ok(valid)
            } else {
                Ok(task)
            }
        })
    }

    pub fn set_task_parent(
        &self,
        task_id: &str,
        parent_task_id: Option<&str>,
        now: Timestamp,
    ) -> Result<TodoTask, StorageError> {
        let normalized_parent = parent_task_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self.database.in_transaction(|tx| {
            let mut task = get_task_on(tx, task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
            let prev_project_id = task.project_id.clone();
            if let Some(ref pid) = normalized_parent {
                let parent = validate_parent_task_on(tx, &task.id, pid)?;
                // Align subtask's project to its parent's project (matching macOS Reminders behavior)
                task.project_id = parent.project_id;
            }
            task.parent_task_id = normalized_parent;
            task.updated_at = now;
            let valid = task.validated()?;
            persist_task_on(tx, &valid)?;
            if valid.project_id != prev_project_id {
                let descendants = collect_descendant_task_ids_on(tx, &valid.id)?;
                if !descendants.is_empty() {
                    let ts_str = TetherTime::format_iso8601(TetherTime::truncate_ms(now));
                    for child_id in descendants {
                        tx.execute(
                            "UPDATE todo_tasks SET project_id = ?1, updated_at = ?2 WHERE id = ?3;",
                            params![valid.project_id, ts_str, child_id],
                        )?;
                    }
                }
            }
            Ok(valid)
        })
    }

    pub fn delete_task(&self, id: &str) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            let affected_session_ids: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT session_id FROM task_session_bindings WHERE task_id = ?1;",
                )?;
                let rows = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
                rows.filter_map(Result::ok).collect()
            };
            tx.execute(
                "DELETE FROM handoff_rules WHERE scope = 'task' AND scope_id = ?1;",
                params![id],
            )?;
            tx.execute("DELETE FROM todo_tasks WHERE id = ?1;", params![id])?;
            for sid in affected_session_ids {
                sync_primary_task_id_on(tx, &sid)?;
            }
            Ok(())
        })
    }

    // MARK: - Human Task Lifecycle Mutations

    pub fn mark_task_done(
        &self,
        task_id: &str,
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StorageError> {
        self.database.in_transaction(|tx| {
            let existing = get_task_on(tx, task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
            let updated = SessionStateMachine::mark_done(&existing, actor, now)?;
            persist_task_on(tx, &updated)?;
            Ok(updated)
        })
    }

    pub fn archive_task(
        &self,
        task_id: &str,
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StorageError> {
        self.database.in_transaction(|tx| {
            let existing = get_task_on(tx, task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
            let updated = SessionStateMachine::archive_task(&existing, actor, now)?;
            persist_task_on(tx, &updated)?;
            Ok(updated)
        })
    }

    pub fn reopen_task(
        &self,
        task_id: &str,
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<TodoTask, StorageError> {
        self.database.in_transaction(|tx| {
            let existing = get_task_on(tx, task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
            let sessions = list_sessions_on(tx, Some(task_id))?;
            let updated = SessionStateMachine::reopen_task(&existing, &sessions, actor, now)?;
            persist_task_on(tx, &updated)?;
            Ok(updated)
        })
    }

    // MARK: - AgentSessions

    pub fn upsert_session(
        &self,
        session: &AgentSession,
        now: Timestamp,
    ) -> Result<AgentSession, StorageError> {
        Ok(self
            .upsert_session_with_recompute(session, false, now)?
            .session)
    }

    pub fn upsert_session_with_recompute(
        &self,
        session: &AgentSession,
        reject_archived_task: bool,
        now: Timestamp,
    ) -> Result<SessionUpsertResult, StorageError> {
        let ts = TetherTime::truncate_ms(now);
        let valid = session.validated()?;
        self.database.in_transaction(|tx| {
            let mut desired_tids: Vec<String> = valid.task_ids.clone();
            if desired_tids.is_empty() {
                if let Some(ref tid) = valid.task_id {
                    desired_tids.push(tid.clone());
                }
            }
            if reject_archived_task {
                for target_task_id in &desired_tids {
                    let target_task =
                        get_task_on(tx, target_task_id)?.ok_or_else(|| StorageError::NotFound {
                            entity: "TodoTask",
                            id: target_task_id.clone(),
                        })?;
                    if target_task.status == TaskStatus::Archived {
                        return Err(StorageError::CannotBindToArchivedTask {
                            task_id: target_task_id.clone(),
                        });
                    }
                }
            }

            let existing_by_ext =
                get_session_by_external_on(tx, valid.agent_type, &valid.external_session_id)?;
            let existing_by_id = get_session_on(tx, &valid.id)?;
            let old_task_id = existing_by_ext
                .as_ref()
                .and_then(|s| s.task_id.clone())
                .or_else(|| existing_by_id.as_ref().and_then(|s| s.task_id.clone()));

            let mut to_persist = valid;
            if let Some(existing) = existing_by_ext {
                to_persist.id = existing.id;
                to_persist.created_at = existing.created_at;
                if to_persist.task_id.is_none() {
                    to_persist.task_id = existing.task_id;
                }
                persist_session_upsert_on(tx, &to_persist)?;
            } else if let Some(existing) = existing_by_id {
                to_persist.created_at = existing.created_at;
                if to_persist.task_id.is_none() {
                    to_persist.task_id = existing.task_id;
                }
                update_session_by_id_on(tx, &to_persist)?;
            } else {
                persist_session_upsert_on(tx, &to_persist)?;
            }

            // Ensure all desired task bindings exist in N:M table (preserving existing other bindings)
            for tid in &desired_tids {
                ensure_binding_exists_on(tx, tid, &to_persist.id, to_persist.ignored, ts)?;
            }
            sync_primary_task_id_on(tx, &to_persist.id)?;
            hydrate_session_bindings_on(tx, &mut to_persist)?;

            let mut prev_recompute = None;
            if let Some(old_tid) = old_task_id.as_deref() {
                if !desired_tids.iter().any(|d| d == old_tid) {
                    prev_recompute = recompute_task_status_on(tx, old_tid, ts)?;
                }
            }
            let primary_target_tid = desired_tids
                .first()
                .map(String::as_str)
                .or(to_persist.task_id.as_deref());
            let mut target_recompute = None;
            for tid in &desired_tids {
                let rec = recompute_task_status_on(tx, tid, ts)?;
                if Some(tid.as_str()) == primary_target_tid {
                    target_recompute = rec;
                }
            }
            if target_recompute.is_none() {
                if let Some(tid) = primary_target_tid {
                    target_recompute = recompute_task_status_on(tx, tid, ts)?;
                }
            }

            Ok(SessionUpsertResult {
                session: to_persist,
                previous_task: prev_recompute.as_ref().map(|r| r.0.clone()),
                previous_task_fired_triggers: prev_recompute.map(|r| r.1).unwrap_or_default(),
                target_task: target_recompute.as_ref().map(|r| r.0.clone()),
                target_task_fired_triggers: target_recompute.map(|r| r.1).unwrap_or_default(),
            })
        })
    }

    pub fn get_session(&self, id: &str) -> Result<Option<AgentSession>, StorageError> {
        self.database.with_conn(|conn| get_session_on(conn, id))
    }

    pub fn get_session_by_external(
        &self,
        agent_type: AgentType,
        external_session_id: &str,
    ) -> Result<Option<AgentSession>, StorageError> {
        self.database
            .with_conn(|conn| get_session_by_external_on(conn, agent_type, external_session_id))
    }

    pub fn list_sessions(&self, task_id: Option<&str>) -> Result<Vec<AgentSession>, StorageError> {
        self.database
            .with_conn(|conn| list_sessions_on(conn, task_id))
    }

    pub fn list_unbound_sessions(&self) -> Result<Vec<AgentSession>, StorageError> {
        self.database.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, task_id, target_id, agent_type, external_session_id, label, state, ignored,
                        extracted_urls_json, last_hint, environment_mode, ssh_host, workspace_path,
                        last_active_at, last_event_seq, last_event_ts, created_at, updated_at, environment_id
                 FROM agent_sessions
                 WHERE task_id IS NULL
                   AND NOT EXISTS (
                       SELECT 1 FROM task_session_bindings b WHERE b.session_id = agent_sessions.id
                   )
                 ORDER BY last_active_at DESC, created_at ASC;",
            )?;
            let rows = stmt.query_map([], decode_session_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r??);
            }
            Ok(out)
        })
    }

    pub fn bind_session_with_recompute(
        &self,
        session_id: &str,
        to_task_id: &str,
        now: Timestamp,
    ) -> Result<SessionUpsertResult, StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let mut session = get_session_on(tx, session_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "AgentSession",
                id: session_id.to_string(),
            })?;
            let target_task = get_task_on(tx, to_task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: to_task_id.to_string(),
            })?;
            if target_task.status == TaskStatus::Archived {
                return Err(StorageError::CannotBindToArchivedTask {
                    task_id: to_task_id.to_string(),
                });
            }

            // N:M additive binding: keep any existing bindings on other tasks intact
            ensure_binding_exists_on(tx, to_task_id, &session.id, false, ts)?;
            session.updated_at = ts;
            if session.task_id.is_none() {
                session.task_id = Some(to_task_id.to_string());
            }
            persist_session_upsert_on(tx, &session)?;
            sync_primary_task_id_on(tx, &session.id)?;
            hydrate_session_bindings_on(tx, &mut session)?;

            let target_recompute = recompute_task_status_on(tx, to_task_id, ts)?;
            Ok(SessionUpsertResult {
                session,
                previous_task: None,
                previous_task_fired_triggers: Vec::new(),
                target_task: target_recompute.as_ref().map(|r| r.0.clone()),
                target_task_fired_triggers: target_recompute.map(|r| r.1).unwrap_or_default(),
            })
        })
    }

    pub fn unbind_session(
        &self,
        session_id: &str,
        now: Timestamp,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), StorageError> {
        self.unbind_session_from_task(session_id, None, now)
    }

    pub fn unbind_session_from_task(
        &self,
        session_id: &str,
        task_id: Option<&str>,
        now: Timestamp,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let mut session = get_session_on(tx, session_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "AgentSession",
                id: session_id.to_string(),
            })?;
            let removed_task_ids: Vec<String> = if let Some(tid) = task_id {
                delete_binding_on(tx, tid, &session.id)?;
                vec![tid.to_string()]
            } else {
                let all_tids: Vec<String> = list_bindings_for_session_on(tx, &session.id)?
                    .into_iter()
                    .map(|b| b.task_id)
                    .collect();
                tx.execute(
                    "DELETE FROM task_session_bindings WHERE session_id = ?1;",
                    params![session.id],
                )?;
                if all_tids.is_empty() {
                    session.task_id.clone().into_iter().collect()
                } else {
                    all_tids
                }
            };

            session.updated_at = ts;
            sync_primary_task_id_on(tx, &session.id)?;
            hydrate_session_bindings_on(tx, &mut session)?;
            persist_session_upsert_on(tx, &session)?;

            let mut primary_res: Option<(TodoTask, Vec<HandoffTrigger>)> = None;
            for old_tid in &removed_task_ids {
                if let Some(rec) = recompute_task_status_on(tx, old_tid, ts)? {
                    if primary_res.is_none() {
                        primary_res = Some(rec);
                    }
                }
            }
            if let Some((task, triggers)) = primary_res {
                return Ok((session, Some(task), triggers));
            }
            Ok((session, None, Vec::new()))
        })
    }

    pub fn set_session_ignored(
        &self,
        session_id: &str,
        ignored: bool,
        now: Timestamp,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), StorageError> {
        self.set_session_ignored_for_task(session_id, None, ignored, now)
    }

    pub fn set_session_ignored_for_task(
        &self,
        session_id: &str,
        task_id: Option<&str>,
        ignored: bool,
        now: Timestamp,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let mut session = get_session_on(tx, session_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "AgentSession",
                id: session_id.to_string(),
            })?;
            let bindings = list_bindings_for_session_on(tx, &session.id)?;
            let target_tids: Vec<String> = if let Some(tid) = task_id {
                tx.execute(
                    "UPDATE task_session_bindings SET ignored = ?1, updated_at = ?2
                     WHERE task_id = ?3 AND session_id = ?4;",
                    params![
                        if ignored { 1i64 } else { 0i64 },
                        TetherTime::format_iso8601(ts),
                        tid,
                        session.id,
                    ],
                )?;
                if bindings.len() <= 1 {
                    session.ignored = ignored;
                }
                vec![tid.to_string()]
            } else {
                session.ignored = ignored;
                tx.execute(
                    "UPDATE task_session_bindings SET ignored = ?1, updated_at = ?2
                     WHERE session_id = ?3;",
                    params![
                        if ignored { 1i64 } else { 0i64 },
                        TetherTime::format_iso8601(ts),
                        session.id,
                    ],
                )?;
                if bindings.is_empty() {
                    session.task_id.clone().into_iter().collect()
                } else {
                    bindings.into_iter().map(|b| b.task_id).collect()
                }
            };

            session.updated_at = ts;
            persist_session_upsert_on(tx, &session)?;
            hydrate_session_bindings_on(tx, &mut session)?;

            let mut primary_res: Option<(TodoTask, Vec<HandoffTrigger>)> = None;
            for tid in &target_tids {
                if let Some(rec) = recompute_task_status_on(tx, tid, ts)? {
                    if primary_res.is_none() {
                        primary_res = Some(rec);
                    }
                }
            }
            if let Some((task, triggers)) = primary_res {
                return Ok((session, Some(task), triggers));
            }
            Ok((session, None, Vec::new()))
        })
    }

    pub fn update_session_label(
        &self,
        session_id: &str,
        label: &str,
        now: Timestamp,
    ) -> Result<AgentSession, StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let mut session = get_session_on(tx, session_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "AgentSession",
                id: session_id.to_string(),
            })?;
            session.label = label.trim().to_string();
            session.updated_at = ts;
            persist_session_upsert_on(tx, &session)?;
            Ok(session)
        })
    }

    pub fn delete_session(&self, id: &str, now: Timestamp) -> Result<(), StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let existing = get_session_on(tx, id)?;
            let bound_tids: Vec<String> = existing
                .as_ref()
                .map(|s| {
                    if s.task_ids.is_empty() {
                        s.task_id.clone().into_iter().collect()
                    } else {
                        s.task_ids.clone()
                    }
                })
                .unwrap_or_default();
            tx.execute(
                "DELETE FROM handoff_rules WHERE scope = 'session' AND scope_id = ?1;",
                params![id],
            )?;
            tx.execute("DELETE FROM agent_sessions WHERE id = ?1;", params![id])?;
            for tid in bound_tids {
                let _ = recompute_task_status_on(tx, &tid, ts)?;
            }
            Ok(())
        })
    }

    // MARK: - Dispatch, Wild Attach & Target Import

    pub fn dispatch_session(
        &self,
        task_id: &str,
        session: &AgentSession,
        actor: ActionActor,
        now: Timestamp,
    ) -> Result<(AgentSession, TodoTask), StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let existing_task = get_task_on(tx, task_id)?.ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
            let existing_sessions = list_sessions_on(tx, Some(task_id))?;
            let mut to_persist = session.clone();
            to_persist.task_id = Some(task_id.to_string());

            if let Some(existing) =
                get_session_by_external_on(tx, session.agent_type, &session.external_session_id)?
            {
                to_persist.id = existing.id;
                to_persist.created_at = existing.created_at;
                to_persist.target_id = session.target_id.clone().or(existing.target_id);
                to_persist.environment_id =
                    session.environment_id.clone().or(existing.environment_id);
                let is_hook_driven = matches!(
                    existing.state,
                    SessionState::WaitingInput
                        | SessionState::Blocked
                        | SessionState::TurnDone
                        | SessionState::Failed
                        | SessionState::Closed
                );
                let has_newer_or_equal_ts = match (existing.last_event_ts, session.last_event_ts) {
                    (Some(ex_ts), Some(in_ts)) => ex_ts >= in_ts,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                if has_newer_or_equal_ts || is_hook_driven {
                    to_persist.state = existing.state;
                    to_persist.extracted_urls = UrlExtractor::merge_and_deduplicate(&[
                        &existing.extracted_urls,
                        &to_persist.extracted_urls,
                    ]);
                    if !existing.last_hint.is_empty() {
                        to_persist.last_hint = existing.last_hint;
                    }
                    to_persist.last_event_seq = existing.last_event_seq.or(to_persist.last_event_seq);
                    to_persist.last_event_ts = existing.last_event_ts.or(to_persist.last_event_ts);
                    if existing.last_active_at > to_persist.last_active_at {
                        to_persist.last_active_at = existing.last_active_at;
                    }
                    to_persist.ignored = existing.ignored;
                }
            }
            to_persist.updated_at = ts;
            let mut validated_session = to_persist.validated()?;

            let updated_task = SessionStateMachine::prepare_task_for_human_dispatch(
                &existing_task,
                &validated_session,
                &existing_sessions,
                actor,
                ts,
            )?;
            persist_session_upsert_on(tx, &validated_session)?;
            ensure_binding_exists_on(tx, task_id, &validated_session.id, validated_session.ignored, ts)?;
            sync_primary_task_id_on(tx, &validated_session.id)?;
            hydrate_session_bindings_on(tx, &mut validated_session)?;
            if updated_task != existing_task {
                persist_task_on(tx, &updated_task)?;
            }
            Ok((validated_session, updated_task))
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn attach_wild_session(
        &self,
        session: &AgentSession,
        existing_task_id: Option<&str>,
        new_task_title: Option<&str>,
        new_task_project_id: Option<&str>,
        new_task_description: &str,
        new_task_priority: TaskPriority,
        new_task_tags: &[String],
        now: Timestamp,
    ) -> Result<AttachWildSessionResult, StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            let existing_by_ext =
                get_session_by_external_on(tx, session.agent_type, &session.external_session_id)?;
            if let (Some(existing), Some(target_tid)) = (&existing_by_ext, existing_task_id) {
                if existing.is_bound_to(target_tid) {
                    return Err(StorageError::SessionAlreadyBound {
                        session_id: existing.id.clone(),
                        task_id: target_tid.to_string(),
                    });
                }
            }

            let (target_task, created_task) = if let Some(tid) = existing_task_id {
                let found = get_task_on(tx, tid)?.ok_or_else(|| StorageError::NotFound {
                    entity: "TodoTask",
                    id: tid.to_string(),
                })?;
                if found.status == TaskStatus::Archived {
                    return Err(StorageError::CannotBindToArchivedTask {
                        task_id: tid.to_string(),
                    });
                }
                (found, false)
            } else {
                let resolved_title = new_task_title
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if session.label.is_empty() {
                            session.external_session_id.clone()
                        } else {
                            session.label.clone()
                        }
                    });
                if let Some(pid) = new_task_project_id {
                    if get_project_on(tx, pid)?.is_none() {
                        return Err(StorageError::NotFound {
                            entity: "Project",
                            id: pid.to_string(),
                        });
                    }
                }
                let mut draft = TodoTask::new(resolved_title);
                draft.project_id = new_task_project_id.map(str::to_string);
                draft.description = new_task_description.to_string();
                draft.priority = new_task_priority;
                draft.tags = new_task_tags.to_vec();
                draft.created_at = ts;
                draft.updated_at = ts;
                let created = create_task_on(tx, &draft)?;
                (created, true)
            };

            let mut to_persist = session.clone();
            if let Some(existing) = existing_by_ext {
                to_persist.id = existing.id;
                to_persist.created_at = existing.created_at;
                to_persist.task_id = existing.task_id.or_else(|| Some(target_task.id.clone()));
                if to_persist.label.is_empty() {
                    to_persist.label = existing.label;
                }
                if to_persist.extracted_urls.is_empty() {
                    to_persist.extracted_urls = existing.extracted_urls;
                }
                if to_persist.last_hint.is_empty() {
                    to_persist.last_hint = existing.last_hint;
                }
                if to_persist.target_id.is_none() {
                    to_persist.target_id = existing.target_id;
                }
                if to_persist.environment_mode.is_none() {
                    to_persist.environment_mode = existing.environment_mode;
                }
                if to_persist.ssh_host.is_none() {
                    to_persist.ssh_host = existing.ssh_host;
                }
                if to_persist.workspace_path.is_none() {
                    to_persist.workspace_path = existing.workspace_path;
                }
                if to_persist.environment_id.is_none() {
                    to_persist.environment_id = existing.environment_id;
                }
                to_persist.last_event_seq = existing.last_event_seq.or(to_persist.last_event_seq);
                to_persist.last_event_ts = existing.last_event_ts.or(to_persist.last_event_ts);
            } else {
                if to_persist.id.contains(':') || to_persist.id.is_empty() {
                    to_persist.id = new_uuid();
                }
                to_persist.task_id = Some(target_task.id.clone());
            }

            to_persist.updated_at = ts;
            let mut validated_session = to_persist.validated()?;
            persist_session_upsert_on(tx, &validated_session)?;
            ensure_binding_exists_on(tx, &target_task.id, &validated_session.id, false, ts)?;
            sync_primary_task_id_on(tx, &validated_session.id)?;
            hydrate_session_bindings_on(tx, &mut validated_session)?;

            let recomputed = recompute_task_status_on(tx, &target_task.id, ts)?;
            let (final_task, fired_triggers) = recomputed.unwrap_or((target_task, Vec::new()));

            Ok(AttachWildSessionResult {
                session: validated_session,
                task: final_task,
                created_task,
                fired_triggers,
            })
        })
    }

    pub fn import_discovered_targets(
        &self,
        discovered: &[DiscoveredTarget],
        into_project_id: Option<&str>,
        create_projects: bool,
        now: Timestamp,
    ) -> Result<ImportTargetsResult, StorageError> {
        let ts = TetherTime::truncate_ms(now);
        self.database.in_transaction(|tx| {
            if let Some(pid) = into_project_id {
                if get_project_on(tx, pid)?.is_none() {
                    return Err(StorageError::NotFound {
                        entity: "Project",
                        id: pid.to_string(),
                    });
                }
            }

            let mut existing_projects = list_projects_on(tx, false)?;
            let mut existing_targets = list_targets_on(tx, None)?;

            let target_dedup_key = |agent_type: AgentType,
                                    mode: EnvironmentMode,
                                    ssh_host: Option<&str>,
                                    agent_project_id: Option<&str>,
                                    workspace_path: &str,
                                    label: &str|
             -> String {
                let norm_path = workspace_path.trim();
                let norm_host = ssh_host.unwrap_or("").trim().to_ascii_lowercase();
                if !norm_path.is_empty() {
                    format!("{}|{}|{}|{}", agent_type.as_str(), mode.as_str(), norm_host, norm_path)
                } else {
                    let fallback = agent_project_id.unwrap_or(label).trim();
                    format!("{}|{}|{}|{}", agent_type.as_str(), mode.as_str(), norm_host, fallback)
                }
            };

            let mut target_by_key: HashMap<String, WorkspaceTarget> = HashMap::new();
            for t in &existing_targets {
                let key = target_dedup_key(
                    t.agent_type,
                    t.environment_mode,
                    t.ssh_host.as_deref(),
                    t.agent_project_id.as_deref(),
                    &t.workspace_path,
                    &t.label,
                );
                target_by_key.insert(key, t.clone());
            }

            let mut touched_project_ids: HashSet<String> = HashSet::new();
            let mut touched_projects: Vec<Project> = Vec::new();
            let mut resulting_targets: Vec<WorkspaceTarget> = Vec::new();
            let mut created_project_count = 0usize;
            let mut created_target_count = 0usize;

            for item in discovered {
                let key = target_dedup_key(
                    item.agent_type,
                    item.environment_mode,
                    item.ssh_host.as_deref(),
                    item.agent_project_id.as_deref(),
                    &item.workspace_path,
                    &item.label,
                );

                if let Some(mut existing_target) = target_by_key.get(&key).cloned() {
                    let incoming_env = item
                        .environment_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let incoming_proj = item
                        .agent_project_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let mut needs_update = false;
                    if existing_target
                        .environment_id
                        .as_deref()
                        .is_none_or(|s| s.trim().is_empty())
                    {
                        if let Some(env_id) = incoming_env {
                            existing_target.environment_id = Some(env_id);
                            needs_update = true;
                        }
                    }
                    if existing_target
                        .agent_project_id
                        .as_deref()
                        .is_none_or(|s| s.trim().is_empty())
                    {
                        if let Some(ap_id) = incoming_proj {
                            existing_target.agent_project_id = Some(ap_id);
                            needs_update = true;
                        }
                    }
                    if needs_update {
                        existing_target.updated_at = ts;
                        existing_target = update_target_on(tx, &existing_target)?;
                        target_by_key.insert(key, existing_target.clone());
                        if let Some(slot) =
                            existing_targets.iter_mut().find(|t| t.id == existing_target.id)
                        {
                            *slot = existing_target.clone();
                        }
                    }
                    resulting_targets.push(existing_target.clone());
                    if touched_project_ids.insert(existing_target.project_id.clone()) {
                        if let Some(proj) = existing_projects
                            .iter()
                            .find(|p| p.id == existing_target.project_id)
                        {
                            touched_projects.push(proj.clone());
                        }
                    }
                    continue;
                }

                // Resolve or create Project
                let resolved_project: Project = if let Some(explicit_pid) = into_project_id {
                    existing_projects
                        .iter()
                        .find(|p| p.id == explicit_pid)
                        .cloned()
                        .ok_or_else(|| StorageError::NotFound {
                            entity: "Project",
                            id: explicit_pid.to_string(),
                        })?
                } else {
                    let norm_path = item.workspace_path.trim();
                    let matched_by_path = if norm_path.is_empty() {
                        None
                    } else {
                        existing_targets
                            .iter()
                            .find(|t| t.workspace_path.trim() == norm_path)
                            .and_then(|t| existing_projects.iter().find(|p| p.id == t.project_id))
                            .cloned()
                    };

                    let trimmed_name = item.project_name.trim();
                    let fallback_name = if !trimmed_name.is_empty() {
                        trimmed_name.to_string()
                    } else {
                        let lbl = item.label.trim();
                        if !lbl.is_empty() {
                            lbl.to_string()
                        } else {
                            "Imported Project".to_string()
                        }
                    };

                    if let Some(by_path) = matched_by_path {
                        by_path
                    } else if let Some(by_name) = existing_projects
                        .iter()
                        .find(|p| p.name.eq_ignore_ascii_case(&fallback_name))
                        .cloned()
                    {
                        by_name
                    } else if create_projects {
                        let mut p = Project::new(fallback_name);
                        p.created_at = ts;
                        p.updated_at = ts;
                        let created = create_project_on(tx, &p)?;
                        existing_projects.push(created.clone());
                        created_project_count += 1;
                        created
                    } else {
                        continue;
                    }
                };

                let trimmed_label = item.label.trim();
                let safe_label = if trimmed_label.is_empty() {
                    resolved_project.name.clone()
                } else {
                    trimmed_label.to_string()
                };
                let trimmed_path = item.workspace_path.trim().to_string();
                let safe_agent_project_id = item
                    .agent_project_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        if trimmed_path.is_empty() {
                            Some(item.ssh_host.clone().unwrap_or_else(|| safe_label.clone()))
                        } else {
                            None
                        }
                    });

                let mut draft_target = WorkspaceTarget::new(
                    resolved_project.id.clone(),
                    safe_label,
                    item.agent_type,
                    item.environment_mode,
                );
                draft_target.ssh_host = item.ssh_host.clone();
                draft_target.agent_project_id = safe_agent_project_id;
                draft_target.environment_id = item.environment_id.clone();
                draft_target.workspace_path = trimmed_path;
                draft_target.created_at = ts;
                draft_target.updated_at = ts;

                let new_target = create_target_on(tx, &draft_target)?;
                existing_targets.push(new_target.clone());
                target_by_key.insert(key, new_target.clone());
                resulting_targets.push(new_target.clone());
                created_target_count += 1;

                let mut updated_project = resolved_project;
                if updated_project.default_target_id.is_none() {
                    updated_project.default_target_id = Some(new_target.id.clone());
                    updated_project.updated_at = ts;
                    updated_project = update_project_on(tx, &updated_project)?;
                    if let Some(slot) = existing_projects
                        .iter_mut()
                        .find(|p| p.id == updated_project.id)
                    {
                        *slot = updated_project.clone();
                    }
                }
                if touched_project_ids.insert(updated_project.id.clone()) {
                    touched_projects.push(updated_project);
                } else if let Some(slot) = touched_projects
                    .iter_mut()
                    .find(|p| p.id == updated_project.id)
                {
                    *slot = updated_project;
                }
            }

            Ok(ImportTargetsResult {
                projects: touched_projects,
                targets: resulting_targets,
                created_project_count,
                created_target_count,
            })
        })
    }

    pub fn apply_session_event(
        &self,
        event: &SessionStateEvent,
        bind_to_task_id_if_new: Option<&str>,
        event_source: &str,
    ) -> Result<SessionTransitionResult, StorageError> {
        let now = TetherTime::truncate_ms(event.now);
        self.database.in_transaction(|tx| {
            let existing =
                get_session_by_external_on(tx, event.agent_type, &event.external_session_id)?;

            let mut seen_event_ids = HashSet::new();
            if let Some(eid) = event.event_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if has_event_id_or_idem_on(tx, eid)? {
                    seen_event_ids.insert(eid.to_string());
                }
            }
            let mut seen_idem_keys = HashSet::new();
            if let Some(key) = event
                .idempotency_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if has_event_id_or_idem_on(tx, key)? {
                    seen_idem_keys.insert(key.to_string());
                }
            }

            let is_dup_id = event
                .event_id
                .as_deref()
                .is_some_and(|id| seen_event_ids.contains(id))
                || event
                    .idempotency_key
                    .as_deref()
                    .is_some_and(|k| seen_idem_keys.contains(k) || seen_event_ids.contains(k));

            // Path A: Scoped per-task status update (e.g. AI specifies task_id via MCP)
            let result = if let Some(target_tid) = event
                .target_task_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let target_task = get_task_on(tx, target_tid)?.ok_or_else(|| StorageError::NotFound {
                    entity: "TodoTask",
                    id: target_tid.to_string(),
                })?;
                if target_task.status == TaskStatus::Archived {
                    return Err(StorageError::CannotBindToArchivedTask {
                        task_id: target_tid.to_string(),
                    });
                }

                if is_dup_id {
                    let fallback = existing.unwrap_or_else(|| {
                        let mut s = AgentSession::new(event.agent_type, &event.external_session_id);
                        s.task_id = Some(target_tid.to_string());
                        s.state = event.target_state;
                        s.created_at = now;
                        s.updated_at = now;
                        s
                    });
                    SessionTransitionResult {
                        outcome: SessionTransitionOutcome::DuplicateIgnored,
                        session: fallback,
                        previous_task_status: Some(target_task.status),
                        updated_task: Some(target_task.clone()),
                        updated_tasks: vec![target_task],
                        fired_triggers: Vec::new(),
                        task_triggers: Vec::new(),
                    }
                } else {
                    let mut candidate_urls =
                        UrlExtractor::validate_explicit_urls(&event.extracted_urls);
                    if event.target_state == SessionState::TurnDone {
                        if let Some(output) = event
                            .turn_done_output_text
                            .as_deref()
                            .filter(|s| !s.is_empty())
                        {
                            let extracted = UrlExtractor::extract_urls(output);
                            candidate_urls = UrlExtractor::merge_and_deduplicate(&[
                                &candidate_urls,
                                &extracted,
                            ]);
                        }
                    }
                    let normalized_hint = SessionStateMachine::bounded_hint(event.hint.as_deref())
                        .or_else(|| {
                            if event.target_state == SessionState::TurnDone {
                                SessionStateMachine::bounded_hint(
                                    event.turn_done_output_text.as_deref(),
                                )
                            } else {
                                None
                            }
                        })
                        .filter(|s| !s.is_empty());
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

                    let (outcome, mut sess) = if let Some(mut ex) = existing {
                        ex.extracted_urls = UrlExtractor::merge_and_deduplicate(&[
                            &ex.extracted_urls,
                            &candidate_urls,
                        ]);
                        if let Some(lbl) = trimmed_label {
                            ex.label = lbl;
                        }
                        if let Some(mode) = event.environment_mode {
                            ex.environment_mode = Some(mode);
                        }
                        if let Some(ssh) = trimmed_ssh {
                            ex.ssh_host = Some(ssh);
                        }
                        if let Some(ws) = trimmed_ws {
                            ex.workspace_path = Some(ws);
                        }
                        if let Some(seq) = event.event_seq {
                            if ex.last_event_seq.is_none_or(|prev| seq > prev) {
                                ex.last_event_seq = Some(seq);
                            }
                        }
                        if let Some(ts) = event.event_ts {
                            if ex.last_event_ts.is_none_or(|prev| ts > prev) {
                                ex.last_event_ts = Some(ts);
                            }
                        }
                        ex.last_active_at = now;
                        ex.updated_at = now;
                        (SessionTransitionOutcome::Applied, ex)
                    } else {
                        let mut s =
                            AgentSession::new(event.agent_type, &event.external_session_id);
                        s.task_id = Some(target_tid.to_string());
                        s.state = event.target_state;
                        s.extracted_urls = candidate_urls;
                        s.last_hint = normalized_hint.clone().unwrap_or_default();
                        if let Some(lbl) = trimmed_label {
                            s.label = lbl;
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

                    if sess.task_id.is_none() {
                        sess.task_id = Some(target_tid.to_string());
                    }
                    let validated = sess.validated()?;
                    persist_session_upsert_on(tx, &validated)?;
                    ensure_binding_exists_on(tx, target_tid, &validated.id, false, now)?;

                    let bindings_after = list_bindings_for_session_on(tx, &validated.id)?;
                    let binding_ignored = bindings_after
                        .iter()
                        .find(|b| b.task_id == target_tid)
                        .map(|b| b.ignored)
                        .unwrap_or(false);

                    // Update this task's independent binding override
                    tx.execute(
                        "UPDATE task_session_bindings
                         SET state_override = ?1,
                             hint_override = COALESCE(?2, hint_override),
                             updated_at = ?3
                         WHERE task_id = ?4 AND session_id = ?5;",
                        params![
                            event.target_state.as_str(),
                            normalized_hint,
                            TetherTime::format_iso8601(now),
                            target_tid,
                            validated.id,
                        ],
                    )?;

                    // If this session is bound ONLY to this task, keep agent_sessions.state/last_hint in sync too
                    let mut final_sess = validated;
                    if bindings_after.len() <= 1 {
                        final_sess.state = event.target_state;
                        if let Some(ref h) = normalized_hint {
                            final_sess.last_hint = h.clone();
                        }
                        persist_session_upsert_on(tx, &final_sess)?;
                    }
                    sync_primary_task_id_on(tx, &final_sess.id)?;
                    hydrate_session_bindings_on(tx, &mut final_sess)?;

                    // Recompute ONLY the targeted task
                    let prev_status = target_task.status;
                    let target_sessions = list_sessions_on(tx, Some(target_tid))?;
                    let next_status =
                        TodoStateAggregator::compute_task_status(prev_status, &target_sessions);
                    let mut updated_target = target_task;
                    if next_status != prev_status {
                        updated_target.status = next_status;
                        updated_target.updated_at = now;
                        persist_task_on(tx, &updated_target)?;
                    }
                    let triggers = SessionStateMachine::triggers_for_task_transition(
                        event.target_state,
                        binding_ignored,
                        prev_status,
                        updated_target.status,
                    );
                    let task_triggers = if triggers.is_empty() {
                        Vec::new()
                    } else {
                        vec![(updated_target.clone(), triggers.clone())]
                    };
                    SessionTransitionResult {
                        outcome,
                        session: final_sess,
                        previous_task_status: Some(prev_status),
                        updated_task: Some(updated_target.clone()),
                        updated_tasks: vec![updated_target],
                        fired_triggers: triggers,
                        task_triggers,
                    }
                }
            } else {
                // Path B: Unscoped session-level event (Hook, ls_poll, or unscoped MCP)
                let mut result = SessionStateMachine::apply_session_event(
                    event,
                    existing.as_ref(),
                    None,
                    &[],
                    &seen_event_ids,
                    &seen_idem_keys,
                );

                // Check if an explicit/new-turn unscoped event needs to clear per-task overrides
                // even when session-level state was already equal to target_state.
                let mut cleared_any_override = false;
                let existing_bindings = if let Some(ref ex) = existing {
                    list_bindings_for_session_on(tx, &ex.id)?
                } else {
                    Vec::new()
                };
                if !is_dup_id
                    && result.outcome != SessionTransitionOutcome::StaleIgnored
                    && !event.preserve_blocked
                    && existing_bindings.iter().any(|b| b.state_override.is_some())
                {
                    cleared_any_override = true;
                    if matches!(
                        result.outcome,
                        SessionTransitionOutcome::DuplicateIgnored
                            | SessionTransitionOutcome::MetadataMerged
                    ) {
                        result.outcome = SessionTransitionOutcome::Applied;
                        result.session.last_active_at = now;
                        result.session.updated_at = now;
                    }
                }

                match result.outcome {
                    SessionTransitionOutcome::Applied
                    | SessionTransitionOutcome::CreatedStub
                    | SessionTransitionOutcome::MetadataMerged => {
                        if existing.is_none() {
                            if let Some(bind_tid) = bind_to_task_id_if_new {
                                let _ = get_task_on(tx, bind_tid)?.ok_or_else(|| {
                                    StorageError::NotFound {
                                        entity: "TodoTask",
                                        id: bind_tid.to_string(),
                                    }
                                })?;
                                result.session.task_id = Some(bind_tid.to_string());
                            }
                        }
                        let mut validated_session = result.session.validated()?;
                        persist_session_upsert_on(tx, &validated_session)?;

                        if existing.is_none() {
                            if let Some(bind_tid) = bind_to_task_id_if_new {
                                ensure_binding_exists_on(
                                    tx,
                                    bind_tid,
                                    &validated_session.id,
                                    validated_session.ignored,
                                    now,
                                )?;
                            }
                        }

                        // Sync per-task bindings according to A1 + A2 rules
                        let bindings = list_bindings_for_session_on(tx, &validated_session.id)?;
                        let mut preserved_task_ids: HashSet<String> = HashSet::new();

                        for b in &bindings {
                            let should_clear = if !event.preserve_blocked {
                                // New user turn (UserPromptSubmit/PreInvocation/SessionStart),
                                // WaitingInput/Failed/Closed, or explicit unscoped MCP: sync all bound tasks
                                true
                            } else if b.state_override == Some(SessionState::Blocked) {
                                // A1: Stop / PostToolUse / ls_poll Running+IDLE never overwrite Blocked
                                false
                            } else if event.target_state == SessionState::Running
                                && b.state_override.is_some()
                            {
                                // Mid-turn PostToolUse / ls_poll Running preserves per-task state set in this turn
                                false
                            } else {
                                // Stop / IDLE on a non-blocked task returns it to linked TurnDone
                                result.outcome == SessionTransitionOutcome::Applied
                            };

                            if should_clear && (b.state_override.is_some() || b.hint_override.is_some()) {
                                tx.execute(
                                    "UPDATE task_session_bindings
                                     SET state_override = NULL, hint_override = NULL, updated_at = ?1
                                     WHERE task_id = ?2 AND session_id = ?3;",
                                    params![
                                        TetherTime::format_iso8601(now),
                                        b.task_id,
                                        validated_session.id,
                                    ],
                                )?;
                            } else if !should_clear {
                                preserved_task_ids.insert(b.task_id.clone());
                            }
                        }

                        sync_primary_task_id_on(tx, &validated_session.id)?;
                        hydrate_session_bindings_on(tx, &mut validated_session)?;
                        result.session = validated_session;

                        // Recompute EVERY bound task of this session
                        let mut updated_tasks = Vec::new();
                        let mut task_triggers = Vec::new();
                        let mut all_triggers = Vec::new();
                        let mut first_prev_status = None;

                        for b in &bindings {
                            let Some(prev_task) = get_task_on(tx, &b.task_id)? else {
                                continue;
                            };
                            if first_prev_status.is_none() {
                                first_prev_status = Some(prev_task.status);
                            }
                            let t_sessions = list_sessions_on(tx, Some(&b.task_id))?;
                            let next_status = TodoStateAggregator::compute_task_status(
                                prev_task.status,
                                &t_sessions,
                            );
                            let mut next_task = prev_task.clone();
                            if next_status != prev_task.status {
                                next_task.status = next_status;
                                next_task.updated_at = now;
                                persist_task_on(tx, &next_task)?;
                            }

                            let task_was_transitioned = matches!(
                                result.outcome,
                                SessionTransitionOutcome::Applied
                                    | SessionTransitionOutcome::CreatedStub
                            ) && !preserved_task_ids.contains(&b.task_id);

                            if task_was_transitioned || cleared_any_override {
                                let eff_state =
                                    result.session.effective_state_for_task(&b.task_id);
                                let trigs = SessionStateMachine::triggers_for_task_transition(
                                    eff_state,
                                    b.ignored,
                                    prev_task.status,
                                    next_task.status,
                                );
                                if !trigs.is_empty() {
                                    for tr in &trigs {
                                        if !all_triggers.contains(tr) {
                                            all_triggers.push(*tr);
                                        }
                                    }
                                    task_triggers.push((next_task.clone(), trigs));
                                }
                            }
                            updated_tasks.push(next_task);
                        }

                        // If session is unbound, still expose session-level triggers on Applied/CreatedStub
                        if bindings.is_empty()
                            && matches!(
                                result.outcome,
                                SessionTransitionOutcome::Applied
                                    | SessionTransitionOutcome::CreatedStub
                            )
                            && !result.session.ignored
                        {
                            match result.session.state {
                                SessionState::WaitingInput => {
                                    all_triggers.push(HandoffTrigger::OnWaitingInput)
                                }
                                SessionState::Failed => {
                                    all_triggers.push(HandoffTrigger::OnSessionFailed)
                                }
                                SessionState::TurnDone => {
                                    all_triggers.push(HandoffTrigger::OnTurnDone)
                                }
                                SessionState::Queued
                                | SessionState::Running
                                | SessionState::Blocked
                                | SessionState::Closed => {}
                            }
                        }

                        result.previous_task_status = first_prev_status;
                        result.updated_task = updated_tasks.first().cloned();
                        result.updated_tasks = updated_tasks;
                        result.fired_triggers = all_triggers;
                        result.task_triggers = task_triggers;
                    }
                    SessionTransitionOutcome::StaleIgnored
                    | SessionTransitionOutcome::DuplicateIgnored => {
                        if let Some(ref ex) = existing {
                            let mut hydrated = ex.clone();
                            hydrate_session_bindings_on(tx, &mut hydrated)?;
                            result.session = hydrated;
                        }
                    }
                }
                result
            };

            let norm_eid = event
                .event_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let norm_idem = event
                .idempotency_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if result.outcome != SessionTransitionOutcome::DuplicateIgnored
                && (norm_eid.is_some() || norm_idem.is_some() || event_source != "state_machine")
            {
                let effective_eid = norm_eid.clone().unwrap_or_else(new_uuid);
                let effective_idem = norm_idem.or(norm_eid);
                let effective_payload = if event.payload_json.trim().is_empty() {
                    "{}".to_string()
                } else {
                    event.payload_json.clone()
                };
                let log = EventLog {
                    id: effective_eid,
                    source: event_source.to_string(),
                    agent_type: Some(event.agent_type),
                    external_session_id: Some(event.external_session_id.clone()),
                    event_type: event.target_state.as_str().to_string(),
                    idempotency_key: effective_idem,
                    payload_json: effective_payload,
                    received_at: event.now,
                    processed_ok: result.outcome != SessionTransitionOutcome::StaleIgnored,
                    error_message: None,
                };
                append_event_log_on(tx, &log)?;
            }

            Ok(result)
        })
    }

    // MARK: - HandoffRules

    pub fn upsert_rule(&self, rule: &HandoffRule) -> Result<HandoffRule, StorageError> {
        self.database.in_transaction(|tx| upsert_rule_on(tx, rule))
    }

    pub fn get_rule(&self, id: &str) -> Result<Option<HandoffRule>, StorageError> {
        self.database.with_conn(|conn| {
            conn.query_row(
                "SELECT id, scope, scope_id, trigger_event, conditions_json, actions_json, enabled, created_at, updated_at
                 FROM handoff_rules WHERE id = ?1;",
                params![id],
                decode_rule_row,
            )
            .optional()?
            .transpose()
        })
    }

    pub fn list_rules(
        &self,
        scope: Option<HandoffScope>,
        scope_id: Option<&str>,
    ) -> Result<Vec<HandoffRule>, StorageError> {
        self.database
            .with_conn(|conn| list_rules_on(conn, scope, scope_id))
    }

    pub fn list_applicable_rules(
        &self,
        project_id: Option<&str>,
        task_id: Option<&str>,
        session_id: Option<&str>,
        trigger_event: Option<HandoffTrigger>,
    ) -> Result<Vec<HandoffRule>, StorageError> {
        self.database.with_conn(|conn| {
            let mut scope_conds: Vec<&'static str> =
                vec!["(scope = 'global' AND scope_id IS NULL)"];
            let mut bind_vals: Vec<String> = Vec::new();

            if let Some(pid) = project_id.filter(|s| !s.is_empty()) {
                scope_conds.push("(scope = 'project' AND scope_id = ?)");
                bind_vals.push(pid.to_string());
            }
            if let Some(tid) = task_id.filter(|s| !s.is_empty()) {
                scope_conds.push("(scope = 'task' AND scope_id = ?)");
                bind_vals.push(tid.to_string());
            }
            if let Some(sid) = session_id.filter(|s| !s.is_empty()) {
                scope_conds.push("(scope = 'session' AND scope_id = ?)");
                bind_vals.push(sid.to_string());
            }

            let mut where_sql = format!("({})", scope_conds.join(" OR "));
            if let Some(trig) = trigger_event {
                where_sql.push_str(" AND trigger_event = ?");
                bind_vals.push(trig.as_str().to_string());
            }
            let sql = format!(
                "SELECT id, scope, scope_id, trigger_event, conditions_json, actions_json, enabled, created_at, updated_at
                 FROM handoff_rules WHERE {where_sql};"
            );
            let mut stmt = conn.prepare(&sql)?;
            let params_refs: Vec<&dyn rusqlite::ToSql> =
                bind_vals.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            let rows = stmt.query_map(params_refs.as_slice(), decode_rule_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r??);
            }
            Ok(out)
        })
    }

    pub fn delete_rule(&self, id: &str) -> Result<(), StorageError> {
        self.database.with_conn(|conn| {
            conn.execute("DELETE FROM handoff_rules WHERE id = ?1;", params![id])?;
            Ok(())
        })
    }

    pub fn seed_default_global_rules_if_empty(&self, now: Timestamp) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            let existing = list_rules_on(tx, Some(HandoffScope::Global), None)?;
            if existing.is_empty() {
                for rule in HandoffRule::default_global_rules(now) {
                    let _ = upsert_rule_on(tx, &rule)?;
                }
            }
            Ok(())
        })
    }

    // MARK: - EventLogs

    pub fn append_event_log(&self, log: &EventLog) -> Result<EventLog, StorageError> {
        self.database.in_transaction(|tx| {
            append_event_log_on(tx, log)?;
            Ok(log.clone())
        })
    }

    pub fn has_event_id_or_idempotency_key(&self, key: &str) -> Result<bool, StorageError> {
        self.database
            .with_conn(|conn| has_event_id_or_idem_on(conn, key))
    }

    pub fn list_event_logs(
        &self,
        agent_type: Option<AgentType>,
        external_session_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventLog>, StorageError> {
        self.database.with_conn(|conn| {
            let mut clauses: Vec<&'static str> = Vec::new();
            let mut bind_vals: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
            if let Some(agent) = agent_type {
                clauses.push("agent_type = ?");
                bind_vals.push(Box::new(agent.as_str().to_string()));
            }
            if let Some(ext) = external_session_id {
                clauses.push("external_session_id = ?");
                bind_vals.push(Box::new(ext.to_string()));
            }
            let where_clause = if clauses.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", clauses.join(" AND "))
            };
            bind_vals.push(Box::new(limit.max(1) as i64));
            let sql = format!(
                "SELECT event_uuid, source, agent_type, external_session_id, event_type,
                        idempotency_key, payload_json, received_at, processed_ok, error_message
                 FROM event_logs {where_clause}
                 ORDER BY received_at DESC, id DESC
                 LIMIT ?;"
            );
            let mut stmt = conn.prepare(&sql)?;
            let params_refs: Vec<&dyn rusqlite::ToSql> =
                bind_vals.iter().map(|b| b.as_ref()).collect();
            let rows = stmt.query_map(params_refs.as_slice(), decode_event_log_row)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r??);
            }
            Ok(out)
        })
    }

    // MARK: - Apple Reminders Sync Mappings & Task Links

    pub fn list_reminders_mappings(
        &self,
    ) -> Result<Vec<crate::adapters::RemindersProjectMapping>, StorageError> {
        self.database.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT project_id, reminder_list_id, reminder_list_name, enabled, last_synced_at
                 FROM reminders_project_mappings
                 ORDER BY project_id ASC;",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(crate::adapters::RemindersProjectMapping {
                    project_id: row.get(0)?,
                    reminder_list_id: row.get(1)?,
                    reminder_list_name: row.get(2)?,
                    enabled: row.get::<_, i64>(3)? != 0,
                    last_synced_at: row.get(4)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn upsert_reminders_mapping(
        &self,
        mapping: &crate::adapters::RemindersProjectMapping,
    ) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            // Strict 1:1 enforcement: reject binding a Reminder list already owned by another project
            let conflict: Option<String> = tx
                .query_row(
                    "SELECT COALESCE(p.name, m.project_id)
                     FROM reminders_project_mappings m
                     LEFT JOIN projects p ON p.id = m.project_id
                     WHERE m.reminder_list_id = ?1 AND m.project_id != ?2
                     LIMIT 1;",
                    params![mapping.reminder_list_id, mapping.project_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(other_project) = conflict {
                return Err(StorageError::ReminderListAlreadyBound {
                    list_name: mapping.reminder_list_name.clone(),
                    project_name: other_project,
                });
            }

            tx.execute(
                "INSERT INTO reminders_project_mappings (
                    project_id, reminder_list_id, reminder_list_name, enabled, last_synced_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(project_id) DO UPDATE SET
                    reminder_list_id = excluded.reminder_list_id,
                    reminder_list_name = excluded.reminder_list_name,
                    enabled = excluded.enabled,
                    last_synced_at = excluded.last_synced_at;",
                params![
                    mapping.project_id,
                    mapping.reminder_list_id,
                    mapping.reminder_list_name,
                    if mapping.enabled { 1i64 } else { 0i64 },
                    mapping.last_synced_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_reminders_mapping(&self, project_id: &str) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            tx.execute(
                "DELETE FROM reminders_project_mappings WHERE project_id = ?1;",
                params![project_id],
            )?;
            Ok(())
        })
    }

    pub fn list_reminders_task_links(
        &self,
        reminder_list_id: Option<&str>,
    ) -> Result<Vec<crate::adapters::RemindersTaskLink>, StorageError> {
        self.database.with_conn(|conn| {
            let mut out = Vec::new();
            if let Some(lid) = reminder_list_id {
                let mut stmt = conn.prepare(
                    "SELECT task_id, reminder_id, reminder_list_id, last_tether_done,
                            last_reminder_completed, last_synced_title, last_synced_at
                     FROM reminders_task_links WHERE reminder_list_id = ?1;",
                )?;
                let rows = stmt.query_map(params![lid], |row| {
                    Ok(crate::adapters::RemindersTaskLink {
                        task_id: row.get(0)?,
                        reminder_id: row.get(1)?,
                        reminder_list_id: row.get(2)?,
                        last_tether_done: row.get::<_, i64>(3)? != 0,
                        last_reminder_completed: row.get::<_, i64>(4)? != 0,
                        last_synced_title: row.get(5)?,
                        last_synced_at: row.get(6)?,
                    })
                })?;
                for r in rows {
                    out.push(r?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT task_id, reminder_id, reminder_list_id, last_tether_done,
                            last_reminder_completed, last_synced_title, last_synced_at
                     FROM reminders_task_links;",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok(crate::adapters::RemindersTaskLink {
                        task_id: row.get(0)?,
                        reminder_id: row.get(1)?,
                        reminder_list_id: row.get(2)?,
                        last_tether_done: row.get::<_, i64>(3)? != 0,
                        last_reminder_completed: row.get::<_, i64>(4)? != 0,
                        last_synced_title: row.get(5)?,
                        last_synced_at: row.get(6)?,
                    })
                })?;
                for r in rows {
                    out.push(r?);
                }
            }
            Ok(out)
        })
    }

    pub fn get_reminders_task_link_by_task(
        &self,
        task_id: &str,
    ) -> Result<Option<crate::adapters::RemindersTaskLink>, StorageError> {
        self.database.with_conn(|conn| {
            conn.query_row(
                "SELECT task_id, reminder_id, reminder_list_id, last_tether_done,
                        last_reminder_completed, last_synced_title, last_synced_at
                 FROM reminders_task_links WHERE task_id = ?1;",
                params![task_id],
                |row| {
                    Ok(crate::adapters::RemindersTaskLink {
                        task_id: row.get(0)?,
                        reminder_id: row.get(1)?,
                        reminder_list_id: row.get(2)?,
                        last_tether_done: row.get::<_, i64>(3)? != 0,
                        last_reminder_completed: row.get::<_, i64>(4)? != 0,
                        last_synced_title: row.get(5)?,
                        last_synced_at: row.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
        })
    }

    pub fn upsert_reminders_task_link(
        &self,
        link: &crate::adapters::RemindersTaskLink,
    ) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            tx.execute(
                "INSERT INTO reminders_task_links (
                    task_id, reminder_id, reminder_list_id, last_tether_done,
                    last_reminder_completed, last_synced_title, last_synced_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(task_id) DO UPDATE SET
                    reminder_id = excluded.reminder_id,
                    reminder_list_id = excluded.reminder_list_id,
                    last_tether_done = excluded.last_tether_done,
                    last_reminder_completed = excluded.last_reminder_completed,
                    last_synced_title = excluded.last_synced_title,
                    last_synced_at = excluded.last_synced_at;",
                params![
                    link.task_id,
                    link.reminder_id,
                    link.reminder_list_id,
                    if link.last_tether_done { 1i64 } else { 0i64 },
                    if link.last_reminder_completed { 1i64 } else { 0i64 },
                    link.last_synced_title,
                    link.last_synced_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_reminders_task_link(&self, task_id: &str) -> Result<(), StorageError> {
        self.database.in_transaction(|tx| {
            tx.execute(
                "DELETE FROM reminders_task_links WHERE task_id = ?1;",
                params![task_id],
            )?;
            Ok(())
        })
    }
}

// MARK: - Low-level connection/transaction helpers

fn create_project_on(conn: &Connection, project: &Project) -> Result<Project, StorageError> {
    let valid = project.validated()?;
    let post_actions_json = serde_json::to_string(&valid.post_actions)?;
    conn.execute(
        "INSERT INTO projects (
            id, name, color_or_icon, default_target_id, pinned, post_actions_json, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8);",
        params![
            valid.id,
            valid.name,
            valid.color_or_icon,
            valid.default_target_id,
            if valid.pinned { 1i64 } else { 0i64 },
            post_actions_json,
            TetherTime::format_iso8601(valid.created_at),
            TetherTime::format_iso8601(valid.updated_at),
        ],
    )?;
    Ok(valid)
}

fn get_project_on(conn: &Connection, id: &str) -> Result<Option<Project>, StorageError> {
    conn.query_row(
        "SELECT id, name, color_or_icon, default_target_id, pinned, post_actions_json, created_at, updated_at
         FROM projects WHERE id = ?1;",
        params![id],
        decode_project_row,
    )
    .optional()?
    .transpose()
}

fn list_projects_on(conn: &Connection, pinned_first: bool) -> Result<Vec<Project>, StorageError> {
    let order = if pinned_first {
        "ORDER BY pinned DESC, updated_at DESC, name ASC"
    } else {
        "ORDER BY name ASC"
    };
    let sql = format!(
        "SELECT id, name, color_or_icon, default_target_id, pinned, post_actions_json, created_at, updated_at
         FROM projects {order};"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], decode_project_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r??);
    }
    Ok(out)
}

fn update_project_on(conn: &Connection, project: &Project) -> Result<Project, StorageError> {
    let valid = project.validated()?;
    if get_project_on(conn, &valid.id)?.is_none() {
        return Err(StorageError::NotFound {
            entity: "Project",
            id: valid.id.clone(),
        });
    }
    let post_actions_json = serde_json::to_string(&valid.post_actions)?;
    conn.execute(
        "UPDATE projects
         SET name = ?1, color_or_icon = ?2, default_target_id = ?3, pinned = ?4, post_actions_json = ?5, updated_at = ?6
         WHERE id = ?7;",
        params![
            valid.name,
            valid.color_or_icon,
            valid.default_target_id,
            if valid.pinned { 1i64 } else { 0i64 },
            post_actions_json,
            TetherTime::format_iso8601(valid.updated_at),
            valid.id,
        ],
    )?;
    Ok(valid)
}

fn create_target_on(conn: &Connection, target: &WorkspaceTarget) -> Result<WorkspaceTarget, StorageError> {
    let valid = target.validated()?;
    conn.execute(
        "INSERT INTO workspace_targets (
            id, project_id, label, agent_type, environment_mode, ssh_host,
            agent_project_id, environment_id, workspace_path, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11);",
        params![
            valid.id,
            valid.project_id,
            valid.label,
            valid.agent_type.as_str(),
            valid.environment_mode.as_str(),
            valid.ssh_host,
            valid.agent_project_id,
            valid.environment_id,
            valid.workspace_path,
            TetherTime::format_iso8601(valid.created_at),
            TetherTime::format_iso8601(valid.updated_at),
        ],
    )?;
    Ok(valid)
}

fn get_target_on(conn: &Connection, id: &str) -> Result<Option<WorkspaceTarget>, StorageError> {
    conn.query_row(
        "SELECT id, project_id, label, agent_type, environment_mode, ssh_host,
                agent_project_id, environment_id, workspace_path, created_at, updated_at
         FROM workspace_targets WHERE id = ?1;",
        params![id],
        decode_target_row,
    )
    .optional()?
    .transpose()
}

fn list_targets_on(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<WorkspaceTarget>, StorageError> {
    let mut out = Vec::new();
    if let Some(pid) = project_id {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, label, agent_type, environment_mode, ssh_host,
                    agent_project_id, environment_id, workspace_path, created_at, updated_at
             FROM workspace_targets WHERE project_id = ?1 ORDER BY label ASC;",
        )?;
        let rows = stmt.query_map(params![pid], decode_target_row)?;
        for r in rows {
            out.push(r??);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, project_id, label, agent_type, environment_mode, ssh_host,
                    agent_project_id, environment_id, workspace_path, created_at, updated_at
             FROM workspace_targets ORDER BY label ASC;",
        )?;
        let rows = stmt.query_map([], decode_target_row)?;
        for r in rows {
            out.push(r??);
        }
    }
    Ok(out)
}

fn update_target_on(conn: &Connection, target: &WorkspaceTarget) -> Result<WorkspaceTarget, StorageError> {
    let valid = target.validated()?;
    if get_target_on(conn, &valid.id)?.is_none() {
        return Err(StorageError::NotFound {
            entity: "WorkspaceTarget",
            id: valid.id.clone(),
        });
    }
    conn.execute(
        "UPDATE workspace_targets
         SET project_id = ?1, label = ?2, agent_type = ?3, environment_mode = ?4, ssh_host = ?5,
             agent_project_id = ?6, environment_id = ?7, workspace_path = ?8, updated_at = ?9
         WHERE id = ?10;",
        params![
            valid.project_id,
            valid.label,
            valid.agent_type.as_str(),
            valid.environment_mode.as_str(),
            valid.ssh_host,
            valid.agent_project_id,
            valid.environment_id,
            valid.workspace_path,
            TetherTime::format_iso8601(valid.updated_at),
            valid.id,
        ],
    )?;
    Ok(valid)
}

fn validate_parent_task_on(
    conn: &Connection,
    task_id: &str,
    parent_id: &str,
) -> Result<TodoTask, StorageError> {
    if task_id == parent_id {
        return Err(StorageError::InvalidParentTask(
            "Cannot mount a task as a subtask of itself".to_string(),
        ));
    }
    let parent = get_task_on(conn, parent_id)?.ok_or_else(|| StorageError::NotFound {
        entity: "TodoTask",
        id: parent_id.to_string(),
    })?;
    let mut cursor = parent.parent_task_id.clone();
    let mut hops = 0usize;
    while let Some(ancestor_id) = cursor {
        if ancestor_id == task_id {
            return Err(StorageError::InvalidParentTask(
                "Cannot create a circular subtask cycle".to_string(),
            ));
        }
        hops += 1;
        if hops > 64 {
            return Err(StorageError::InvalidParentTask(
                "Subtask nesting depth limit exceeded".to_string(),
            ));
        }
        cursor = get_task_on(conn, &ancestor_id)?.and_then(|t| t.parent_task_id);
    }
    Ok(parent)
}

fn create_task_on(conn: &Connection, task: &TodoTask) -> Result<TodoTask, StorageError> {
    let mut valid = task.validated()?;
    if let Some(ref pid) = valid.parent_task_id {
        let parent = validate_parent_task_on(conn, &valid.id, pid)?;
        if valid.project_id.is_none() {
            valid.project_id = parent.project_id;
        }
    }
    if !valid.milestones.trim().is_empty() && valid.milestones_updated_at.is_none() {
        valid.milestones_updated_at = Some(TetherTime::truncate_ms(valid.updated_at));
    }
    let tags_json = serde_json::to_string(&valid.tags)?;
    let checklist_json = serde_json::to_string(&valid.checklist)?;
    let post_actions_json = serde_json::to_string(&valid.post_actions)?;
    conn.execute(
        "INSERT INTO todo_tasks (
            id, project_id, title, description, status, priority, tags_json, due_at,
            checklist_json, post_actions_json, created_at, updated_at, completed_at, archived_at,
            parent_task_id, milestones, milestones_updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17);",
        params![
            valid.id,
            valid.project_id,
            valid.title,
            valid.description,
            valid.status.as_str(),
            valid.priority.as_str(),
            tags_json,
            valid.due_at.map(TetherTime::format_iso8601),
            checklist_json,
            post_actions_json,
            TetherTime::format_iso8601(valid.created_at),
            TetherTime::format_iso8601(valid.updated_at),
            valid.completed_at.map(TetherTime::format_iso8601),
            valid.archived_at.map(TetherTime::format_iso8601),
            valid.parent_task_id,
            valid.milestones,
            valid.milestones_updated_at.map(TetherTime::format_iso8601),
        ],
    )?;
    Ok(valid)
}

fn get_task_on(conn: &Connection, id: &str) -> Result<Option<TodoTask>, StorageError> {
    conn.query_row(
        "SELECT id, project_id, title, description, status, priority, tags_json, due_at,
                checklist_json, post_actions_json, created_at, updated_at, completed_at, archived_at,
                parent_task_id, milestones, milestones_updated_at
         FROM todo_tasks WHERE id = ?1;",
        params![id],
        decode_task_row,
    )
    .optional()?
    .transpose()
}

fn collect_descendant_task_ids_on(
    conn: &Connection,
    root_task_id: &str,
) -> Result<Vec<String>, StorageError> {
    let mut visited = HashSet::new();
    visited.insert(root_task_id.to_string());
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(root_task_id.to_string());
    let mut descendants = Vec::new();

    while let Some(cur) = queue.pop_front() {
        let mut stmt = conn.prepare("SELECT id FROM todo_tasks WHERE parent_task_id = ?1;")?;
        let children: Vec<String> = stmt
            .query_map(params![cur], |row| row.get::<_, String>(0))?
            .filter_map(Result::ok)
            .collect();
        for cid in children {
            if visited.insert(cid.clone()) {
                descendants.push(cid.clone());
                queue.push_back(cid);
            }
        }
    }
    Ok(descendants)
}

fn persist_task_on(conn: &Connection, valid: &TodoTask) -> Result<(), StorageError> {
    let tags_json = serde_json::to_string(&valid.tags)?;
    let checklist_json = serde_json::to_string(&valid.checklist)?;
    let post_actions_json = serde_json::to_string(&valid.post_actions)?;
    conn.execute(
        "UPDATE todo_tasks
         SET project_id = ?1, title = ?2, description = ?3, status = ?4, priority = ?5,
             tags_json = ?6, due_at = ?7, checklist_json = ?8, post_actions_json = ?9,
             updated_at = ?10, completed_at = ?11, archived_at = ?12, parent_task_id = ?13,
             milestones = ?14, milestones_updated_at = ?15
         WHERE id = ?16;",
        params![
            valid.project_id,
            valid.title,
            valid.description,
            valid.status.as_str(),
            valid.priority.as_str(),
            tags_json,
            valid.due_at.map(TetherTime::format_iso8601),
            checklist_json,
            post_actions_json,
            TetherTime::format_iso8601(valid.updated_at),
            valid.completed_at.map(TetherTime::format_iso8601),
            valid.archived_at.map(TetherTime::format_iso8601),
            valid.parent_task_id,
            valid.milestones,
            valid.milestones_updated_at.map(TetherTime::format_iso8601),
            valid.id,
        ],
    )?;
    Ok(())
}

fn ensure_binding_exists_on(
    conn: &Connection,
    task_id: &str,
    session_id: &str,
    ignored: bool,
    now: Timestamp,
) -> Result<(), StorageError> {
    let ts_str = TetherTime::format_iso8601(TetherTime::truncate_ms(now));
    conn.execute(
        "INSERT OR IGNORE INTO task_session_bindings (
            task_id, session_id, state_override, hint_override, ignored, created_at, updated_at
         ) VALUES (?1, ?2, NULL, NULL, ?3, ?4, ?5);",
        params![
            task_id,
            session_id,
            if ignored { 1i64 } else { 0i64 },
            ts_str,
            ts_str,
        ],
    )?;
    Ok(())
}

fn delete_binding_on(
    conn: &Connection,
    task_id: &str,
    session_id: &str,
) -> Result<(), StorageError> {
    conn.execute(
        "DELETE FROM task_session_bindings WHERE task_id = ?1 AND session_id = ?2;",
        params![task_id, session_id],
    )?;
    Ok(())
}

fn sync_primary_task_id_on(conn: &Connection, session_id: &str) -> Result<(), StorageError> {
    let first_tid: Option<String> = conn
        .query_row(
            "SELECT task_id FROM task_session_bindings
             WHERE session_id = ?1
             ORDER BY created_at ASC, task_id ASC
             LIMIT 1;",
            params![session_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    conn.execute(
        "UPDATE agent_sessions SET task_id = ?1 WHERE id = ?2;",
        params![first_tid, session_id],
    )?;
    Ok(())
}

fn decode_binding_row(row: &Row<'_>) -> rusqlite::Result<Result<TaskSessionBinding, StorageError>> {
    let task_id: String = row.get(0)?;
    let session_id: String = row.get(1)?;
    let state_raw: Option<String> = row.get(2)?;
    let hint_override: Option<String> = row.get(3)?;
    let ignored: i64 = row.get(4)?;
    let created_raw: String = row.get(5)?;
    let updated_raw: String = row.get(6)?;

    Ok((|| {
        let state_override = match state_raw {
            Some(ref s) if !s.trim().is_empty() => Some(SessionState::parse(s).ok_or_else(|| {
                StorageError::InvalidColumnData(format!("Invalid binding state_override: {s}"))
            })?),
            _ => None,
        };
        Ok(TaskSessionBinding {
            task_id,
            session_id,
            state_override,
            hint_override,
            ignored: ignored != 0,
            created_at: parse_required_date(&created_raw)?,
            updated_at: parse_required_date(&updated_raw)?,
        })
    })())
}

fn list_bindings_for_session_on(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<TaskSessionBinding>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT task_id, session_id, state_override, hint_override, ignored, created_at, updated_at
         FROM task_session_bindings
         WHERE session_id = ?1
         ORDER BY created_at ASC, task_id ASC;",
    )?;
    let rows = stmt.query_map(params![session_id], decode_binding_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r??);
    }
    Ok(out)
}

fn list_all_bindings_on(conn: &Connection) -> Result<Vec<TaskSessionBinding>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT task_id, session_id, state_override, hint_override, ignored, created_at, updated_at
         FROM task_session_bindings
         ORDER BY created_at ASC, task_id ASC;",
    )?;
    let rows = stmt.query_map([], decode_binding_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r??);
    }
    Ok(out)
}

fn hydrate_session_bindings_on(
    conn: &Connection,
    session: &mut AgentSession,
) -> Result<(), StorageError> {
    let bindings = list_bindings_for_session_on(conn, &session.id)?;
    let task_ids: Vec<String> = bindings.iter().map(|b| b.task_id.clone()).collect();
    session.task_id = task_ids.first().cloned();
    session.task_ids = task_ids;
    session.task_bindings = bindings;
    Ok(())
}

fn get_session_on(conn: &Connection, id: &str) -> Result<Option<AgentSession>, StorageError> {
    let mut found = conn
        .query_row(
            "SELECT id, task_id, target_id, agent_type, external_session_id, label, state, ignored,
                    extracted_urls_json, last_hint, environment_mode, ssh_host, workspace_path,
                    last_active_at, last_event_seq, last_event_ts, created_at, updated_at, environment_id
             FROM agent_sessions WHERE id = ?1;",
            params![id],
            decode_session_row,
        )
        .optional()?
        .transpose()?;
    if let Some(ref mut sess) = found {
        hydrate_session_bindings_on(conn, sess)?;
    }
    Ok(found)
}

fn get_session_by_external_on(
    conn: &Connection,
    agent_type: AgentType,
    external_session_id: &str,
) -> Result<Option<AgentSession>, StorageError> {
    let mut found = conn
        .query_row(
            "SELECT id, task_id, target_id, agent_type, external_session_id, label, state, ignored,
                    extracted_urls_json, last_hint, environment_mode, ssh_host, workspace_path,
                    last_active_at, last_event_seq, last_event_ts, created_at, updated_at, environment_id
             FROM agent_sessions WHERE agent_type = ?1 AND external_session_id = ?2;",
            params![agent_type.as_str(), external_session_id],
            decode_session_row,
        )
        .optional()?
        .transpose()?;
    if let Some(ref mut sess) = found {
        hydrate_session_bindings_on(conn, sess)?;
    }
    Ok(found)
}

fn list_sessions_on(
    conn: &Connection,
    task_id: Option<&str>,
) -> Result<Vec<AgentSession>, StorageError> {
    let mut out = Vec::new();
    if let Some(tid) = task_id {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.task_id, s.target_id, s.agent_type, s.external_session_id, s.label, s.state, s.ignored,
                    s.extracted_urls_json, s.last_hint, s.environment_mode, s.ssh_host, s.workspace_path,
                    s.last_active_at, s.last_event_seq, s.last_event_ts, s.created_at, s.updated_at, s.environment_id
             FROM agent_sessions s
             INNER JOIN task_session_bindings b ON b.session_id = s.id
             WHERE b.task_id = ?1
             ORDER BY s.last_active_at DESC, s.created_at ASC;",
        )?;
        let rows = stmt.query_map(params![tid], decode_session_row)?;
        for r in rows {
            let mut sess = r??;
            hydrate_session_bindings_on(conn, &mut sess)?;
            // Project effective per-task state/hint/ignored for this task view & aggregation
            if let Some(binding) = sess.task_bindings.iter().find(|b| b.task_id == tid).cloned() {
                if let Some(ov_state) = binding.state_override {
                    sess.state = ov_state;
                }
                if let Some(ov_hint) = binding.hint_override.filter(|h| !h.is_empty()) {
                    sess.last_hint = ov_hint;
                }
                sess.ignored = binding.ignored;
            }
            out.push(sess);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, task_id, target_id, agent_type, external_session_id, label, state, ignored,
                    extracted_urls_json, last_hint, environment_mode, ssh_host, workspace_path,
                    last_active_at, last_event_seq, last_event_ts, created_at, updated_at, environment_id
             FROM agent_sessions ORDER BY last_active_at DESC, created_at ASC;",
        )?;
        let rows = stmt.query_map([], decode_session_row)?;
        for r in rows {
            out.push(r??);
        }
        let all_bindings = list_all_bindings_on(conn)?;
        let mut by_session: std::collections::HashMap<String, Vec<TaskSessionBinding>> =
            std::collections::HashMap::new();
        for b in all_bindings {
            by_session.entry(b.session_id.clone()).or_default().push(b);
        }
        for sess in &mut out {
            let bindings = by_session.remove(&sess.id).unwrap_or_default();
            let task_ids: Vec<String> = bindings.iter().map(|b| b.task_id.clone()).collect();
            sess.task_id = task_ids.first().cloned();
            sess.task_ids = task_ids;
            sess.task_bindings = bindings;
        }
    }
    Ok(out)
}

fn persist_session_upsert_on(conn: &Connection, session: &AgentSession) -> Result<(), StorageError> {
    let urls_json = serde_json::to_string(&session.extracted_urls)?;
    conn.execute(
        "INSERT INTO agent_sessions (
            id, task_id, target_id, agent_type, external_session_id, label, state, ignored,
            extracted_urls_json, last_hint, environment_mode, ssh_host, workspace_path,
            last_active_at, last_event_seq, last_event_ts, created_at, updated_at, environment_id
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
         ON CONFLICT(agent_type, external_session_id) DO UPDATE SET
            task_id = excluded.task_id,
            target_id = excluded.target_id,
            label = excluded.label,
            state = excluded.state,
            ignored = excluded.ignored,
            extracted_urls_json = excluded.extracted_urls_json,
            last_hint = excluded.last_hint,
            environment_mode = excluded.environment_mode,
            ssh_host = excluded.ssh_host,
            workspace_path = excluded.workspace_path,
            environment_id = excluded.environment_id,
            last_active_at = excluded.last_active_at,
            last_event_seq = excluded.last_event_seq,
            last_event_ts = excluded.last_event_ts,
            updated_at = excluded.updated_at;",
        params![
            session.id,
            session.task_id,
            session.target_id,
            session.agent_type.as_str(),
            session.external_session_id,
            session.label,
            session.state.as_str(),
            if session.ignored { 1i64 } else { 0i64 },
            urls_json,
            session.last_hint,
            session.environment_mode.map(|m| m.as_str()),
            session.ssh_host,
            session.workspace_path,
            TetherTime::format_iso8601(session.last_active_at),
            session.last_event_seq,
            session.last_event_ts.map(TetherTime::format_iso8601),
            TetherTime::format_iso8601(session.created_at),
            TetherTime::format_iso8601(session.updated_at),
            session.environment_id,
        ],
    )?;
    Ok(())
}

fn update_session_by_id_on(conn: &Connection, session: &AgentSession) -> Result<(), StorageError> {
    let urls_json = serde_json::to_string(&session.extracted_urls)?;
    conn.execute(
        "UPDATE agent_sessions
         SET task_id = ?1, target_id = ?2, agent_type = ?3, external_session_id = ?4,
             label = ?5, state = ?6, ignored = ?7, extracted_urls_json = ?8, last_hint = ?9,
             environment_mode = ?10, ssh_host = ?11, workspace_path = ?12, environment_id = ?13,
             last_active_at = ?14, last_event_seq = ?15, last_event_ts = ?16, updated_at = ?17
         WHERE id = ?18;",
        params![
            session.task_id,
            session.target_id,
            session.agent_type.as_str(),
            session.external_session_id,
            session.label,
            session.state.as_str(),
            if session.ignored { 1i64 } else { 0i64 },
            urls_json,
            session.last_hint,
            session.environment_mode.map(|m| m.as_str()),
            session.ssh_host,
            session.workspace_path,
            session.environment_id,
            TetherTime::format_iso8601(session.last_active_at),
            session.last_event_seq,
            session.last_event_ts.map(TetherTime::format_iso8601),
            TetherTime::format_iso8601(session.updated_at),
            session.id,
        ],
    )?;
    Ok(())
}

fn recompute_task_status_on(
    conn: &Connection,
    task_id: &str,
    now: Timestamp,
) -> Result<Option<(TodoTask, Vec<HandoffTrigger>)>, StorageError> {
    let Some(task) = get_task_on(conn, task_id)? else {
        return Ok(None);
    };
    let sessions = list_sessions_on(conn, Some(task_id))?;
    let (updated, triggers) =
        SessionStateMachine::recompute_after_session_mutation(&task, &sessions, now);
    if updated != task {
        persist_task_on(conn, &updated)?;
    }
    Ok(Some((updated, triggers)))
}

fn upsert_rule_on(conn: &Connection, rule: &HandoffRule) -> Result<HandoffRule, StorageError> {
    let valid = rule.validated()?;
    let conditions_json = serde_json::to_string(&valid.conditions)?;
    let actions_json = serde_json::to_string(&valid.actions)?;

    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id, created_at FROM handoff_rules
             WHERE scope = ?1 AND COALESCE(scope_id, '') = COALESCE(?2, '') AND trigger_event = ?3;",
            params![valid.scope.as_str(), valid.scope_id, valid.trigger_event.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;

    let mut final_rule = valid;
    if let Some((existing_id, existing_created_raw)) = existing {
        final_rule.id = existing_id;
        if let Some(created_at) = TetherTime::parse_iso8601(&existing_created_raw) {
            final_rule.created_at = created_at;
        }
        conn.execute(
            "UPDATE handoff_rules
             SET conditions_json = ?1, actions_json = ?2, enabled = ?3, updated_at = ?4
             WHERE id = ?5;",
            params![
                conditions_json,
                actions_json,
                if final_rule.enabled { 1i64 } else { 0i64 },
                TetherTime::format_iso8601(final_rule.updated_at),
                final_rule.id,
            ],
        )?;
    } else {
        conn.execute(
            "INSERT INTO handoff_rules (
                id, scope, scope_id, trigger_event, conditions_json, actions_json,
                enabled, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9);",
            params![
                final_rule.id,
                final_rule.scope.as_str(),
                final_rule.scope_id,
                final_rule.trigger_event.as_str(),
                conditions_json,
                actions_json,
                if final_rule.enabled { 1i64 } else { 0i64 },
                TetherTime::format_iso8601(final_rule.created_at),
                TetherTime::format_iso8601(final_rule.updated_at),
            ],
        )?;
    }
    Ok(final_rule)
}

fn list_rules_on(
    conn: &Connection,
    scope: Option<HandoffScope>,
    scope_id: Option<&str>,
) -> Result<Vec<HandoffRule>, StorageError> {
    let mut clauses: Vec<&'static str> = Vec::new();
    let mut bind_vals: Vec<String> = Vec::new();
    if let Some(sc) = scope {
        clauses.push("scope = ?");
        bind_vals.push(sc.as_str().to_string());
    }
    if let Some(sid) = scope_id {
        clauses.push("scope_id = ?");
        bind_vals.push(sid.to_string());
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT id, scope, scope_id, trigger_event, conditions_json, actions_json, enabled, created_at, updated_at
         FROM handoff_rules {where_clause} ORDER BY scope ASC, trigger_event ASC;"
    );
    let mut stmt = conn.prepare(&sql)?;
    let params_refs: Vec<&dyn rusqlite::ToSql> =
        bind_vals.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
    let rows = stmt.query_map(params_refs.as_slice(), decode_rule_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r??);
    }
    Ok(out)
}

fn append_event_log_on(conn: &Connection, log: &EventLog) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO event_logs (
            event_uuid, source, agent_type, external_session_id, event_type,
            idempotency_key, payload_json, received_at, processed_ok, error_message
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10);",
        params![
            log.id,
            log.source,
            log.agent_type.map(|a| a.as_str()),
            log.external_session_id,
            log.event_type,
            log.idempotency_key,
            log.payload_json,
            TetherTime::format_iso8601(log.received_at),
            if log.processed_ok { 1i64 } else { 0i64 },
            log.error_message,
        ],
    )?;
    Ok(())
}

fn has_event_id_or_idem_on(conn: &Connection, key: &str) -> Result<bool, StorageError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM event_logs WHERE event_uuid = ?1 OR idempotency_key = ?2 LIMIT 1;",
            params![key, key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

// MARK: - Row decoders

fn decode_json_or_default<T: DeserializeOwned + Default>(raw: Option<String>) -> T {
    let Some(s) = raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return T::default();
    };
    serde_json::from_str(s).unwrap_or_default()
}

fn parse_required_date(raw: &str) -> Result<Timestamp, StorageError> {
    TetherTime::parse_iso8601(raw)
        .ok_or_else(|| StorageError::InvalidColumnData(format!("Invalid ISO-8601 timestamp: {raw}")))
}

fn decode_project_row(row: &Row<'_>) -> rusqlite::Result<Result<Project, StorageError>> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let color_or_icon: String = row.get(2)?;
    let default_target_id: Option<String> = row.get(3)?;
    let pinned: i64 = row.get(4)?;
    let post_actions_json: Option<String> = row.get(5)?;
    let created_raw: String = row.get(6)?;
    let updated_raw: String = row.get(7)?;

    Ok((|| {
        Ok(Project {
            id,
            name,
            color_or_icon,
            default_target_id,
            pinned: pinned != 0,
            post_actions: decode_json_or_default(post_actions_json),
            created_at: parse_required_date(&created_raw)?,
            updated_at: parse_required_date(&updated_raw)?,
        })
    })())
}

fn decode_target_row(row: &Row<'_>) -> rusqlite::Result<Result<WorkspaceTarget, StorageError>> {
    let id: String = row.get(0)?;
    let project_id: String = row.get(1)?;
    let label: String = row.get(2)?;
    let agent_raw: String = row.get(3)?;
    let mode_raw: String = row.get(4)?;
    let ssh_host: Option<String> = row.get(5)?;
    let agent_project_id: Option<String> = row.get(6)?;
    let environment_id: Option<String> = row.get(7)?;
    let workspace_path: String = row.get(8)?;
    let created_raw: String = row.get(9)?;
    let updated_raw: String = row.get(10)?;

    Ok((|| {
        let agent_type = AgentType::parse(&agent_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid agent_type: {agent_raw}"))
        })?;
        let environment_mode = EnvironmentMode::parse(&mode_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid environment_mode: {mode_raw}"))
        })?;
        Ok(WorkspaceTarget {
            id,
            project_id,
            label,
            agent_type,
            environment_mode,
            ssh_host,
            agent_project_id,
            environment_id,
            workspace_path,
            created_at: parse_required_date(&created_raw)?,
            updated_at: parse_required_date(&updated_raw)?,
        })
    })())
}

fn decode_task_row(row: &Row<'_>) -> rusqlite::Result<Result<TodoTask, StorageError>> {
    let id: String = row.get(0)?;
    let project_id: Option<String> = row.get(1)?;
    let title: String = row.get(2)?;
    let description: String = row.get(3)?;
    let status_raw: String = row.get(4)?;
    let priority_raw: String = row.get(5)?;
    let tags_json: Option<String> = row.get(6)?;
    let due_raw: Option<String> = row.get(7)?;
    let checklist_json: Option<String> = row.get(8)?;
    let post_actions_json: Option<String> = row.get(9)?;
    let created_raw: String = row.get(10)?;
    let updated_raw: String = row.get(11)?;
    let completed_raw: Option<String> = row.get(12)?;
    let archived_raw: Option<String> = row.get(13)?;
    let parent_task_id: Option<String> = row.get(14)?;
    let milestones: String = row.get(15)?;
    let milestones_updated_raw: Option<String> = row.get(16)?;

    Ok((|| {
        let status = TaskStatus::parse(&status_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid task status: {status_raw}"))
        })?;
        let priority = TaskPriority::parse(&priority_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid task priority: {priority_raw}"))
        })?;
        Ok(TodoTask {
            id,
            project_id,
            parent_task_id,
            title,
            description,
            milestones,
            milestones_updated_at: milestones_updated_raw
                .as_deref()
                .and_then(TetherTime::parse_iso8601),
            status,
            priority,
            tags: decode_json_or_default(tags_json),
            due_at: due_raw.as_deref().and_then(TetherTime::parse_iso8601),
            checklist: decode_json_or_default(checklist_json),
            post_actions: decode_json_or_default(post_actions_json),
            created_at: parse_required_date(&created_raw)?,
            updated_at: parse_required_date(&updated_raw)?,
            completed_at: completed_raw.as_deref().and_then(TetherTime::parse_iso8601),
            archived_at: archived_raw.as_deref().and_then(TetherTime::parse_iso8601),
        })
    })())
}

fn decode_session_row(row: &Row<'_>) -> rusqlite::Result<Result<AgentSession, StorageError>> {
    let id: String = row.get(0)?;
    let task_id: Option<String> = row.get(1)?;
    let target_id: Option<String> = row.get(2)?;
    let agent_raw: String = row.get(3)?;
    let external_session_id: String = row.get(4)?;
    let label: String = row.get(5)?;
    let state_raw: String = row.get(6)?;
    let ignored: i64 = row.get(7)?;
    let urls_json: Option<String> = row.get(8)?;
    let last_hint: String = row.get(9)?;
    let mode_raw: Option<String> = row.get(10)?;
    let ssh_host: Option<String> = row.get(11)?;
    let workspace_path: Option<String> = row.get(12)?;
    let last_active_raw: String = row.get(13)?;
    let last_event_seq: Option<i64> = row.get(14)?;
    let last_event_ts_raw: Option<String> = row.get(15)?;
    let created_raw: String = row.get(16)?;
    let updated_raw: String = row.get(17)?;
    let environment_id: Option<String> = row.get(18)?;

    Ok((|| {
        let agent_type = AgentType::parse(&agent_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid agent_type: {agent_raw}"))
        })?;
        let state = SessionState::parse(&state_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid session state: {state_raw}"))
        })?;
        let environment_mode = mode_raw.as_deref().and_then(EnvironmentMode::parse);
        let task_ids: Vec<String> = task_id.clone().into_iter().collect();
        Ok(AgentSession {
            id,
            task_id,
            task_ids,
            task_bindings: Vec::new(),
            target_id,
            agent_type,
            external_session_id,
            label,
            state,
            ignored: ignored != 0,
            extracted_urls: decode_json_or_default(urls_json),
            last_hint,
            environment_mode,
            ssh_host,
            workspace_path,
            environment_id,
            last_active_at: parse_required_date(&last_active_raw)?,
            last_event_seq,
            last_event_ts: last_event_ts_raw.as_deref().and_then(TetherTime::parse_iso8601),
            created_at: parse_required_date(&created_raw)?,
            updated_at: parse_required_date(&updated_raw)?,
        })
    })())
}

fn decode_rule_row(row: &Row<'_>) -> rusqlite::Result<Result<HandoffRule, StorageError>> {
    let id: String = row.get(0)?;
    let scope_raw: String = row.get(1)?;
    let scope_id: Option<String> = row.get(2)?;
    let trigger_raw: String = row.get(3)?;
    let conditions_json: Option<String> = row.get(4)?;
    let actions_json: Option<String> = row.get(5)?;
    let enabled: i64 = row.get(6)?;
    let created_raw: String = row.get(7)?;
    let updated_raw: String = row.get(8)?;

    Ok((|| {
        let scope = HandoffScope::parse(&scope_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid rule scope: {scope_raw}"))
        })?;
        let trigger_event = HandoffTrigger::from_alias(&trigger_raw).ok_or_else(|| {
            StorageError::InvalidColumnData(format!("Invalid rule trigger: {trigger_raw}"))
        })?;
        Ok(HandoffRule {
            id,
            scope,
            scope_id,
            trigger_event,
            conditions: decode_json_or_default(conditions_json),
            actions: decode_json_or_default(actions_json),
            enabled: enabled != 0,
            created_at: parse_required_date(&created_raw)?,
            updated_at: parse_required_date(&updated_raw)?,
        })
    })())
}

fn decode_event_log_row(row: &Row<'_>) -> rusqlite::Result<Result<EventLog, StorageError>> {
    let id: String = row.get(0)?;
    let source: String = row.get(1)?;
    let agent_raw: Option<String> = row.get(2)?;
    let external_session_id: Option<String> = row.get(3)?;
    let event_type: String = row.get(4)?;
    let idempotency_key: Option<String> = row.get(5)?;
    let payload_json: String = row.get(6)?;
    let received_raw: String = row.get(7)?;
    let processed_ok: i64 = row.get(8)?;
    let error_message: Option<String> = row.get(9)?;

    Ok((|| {
        Ok(EventLog {
            id,
            source,
            agent_type: agent_raw.as_deref().and_then(AgentType::parse),
            external_session_id,
            event_type,
            idempotency_key,
            payload_json,
            received_at: parse_required_date(&received_raw)?,
            processed_ok: processed_ok != 0,
            error_message,
        })
    })())
}
