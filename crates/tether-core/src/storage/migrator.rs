use crate::domain::TetherTime;
use rusqlite::{params, Connection};
use std::collections::HashSet;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid migration order: {0}")]
    InvalidMigrationOrder(String),
    #[error("Invalid column data: {0}")]
    InvalidColumnData(String),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Validation(#[from] crate::domain::DomainValidationError),
    #[error("{0}")]
    StateMachine(#[from] crate::state_machine::StateMachineError),
    #[error("{entity} not found: {id}")]
    NotFound { entity: &'static str, id: String },
    #[error("Session '{session_id}' is already bound to task '{task_id}'.")]
    SessionAlreadyBound { session_id: String, task_id: String },
    #[error("Cannot bind a session onto archived task '{task_id}'.")]
    CannotBindToArchivedTask { task_id: String },
    #[error("Reminder list '{list_name}' is already linked to project '{project_name}' (1:1 binding enforced).")]
    ReminderListAlreadyBound { list_name: String, project_name: String },
    #[error("Invalid parent task relationship: {0}")]
    InvalidParentTask(String),
}

pub struct DatabaseMigrator;

impl DatabaseMigrator {
    pub fn default_migrations() -> Vec<Migration> {
        vec![
            Migration {
                version: 1,
                name: "initial_schema",
                sql: Self::V1_INITIAL_SCHEMA_SQL,
            },
            Migration {
                version: 2,
                name: "reminders_sync",
                sql: Self::V2_REMINDERS_SYNC_SQL,
            },
            Migration {
                version: 3,
                name: "reminders_strict_one_to_one",
                sql: Self::V3_REMINDERS_STRICT_1_TO_1_SQL,
            },
            Migration {
                version: 4,
                name: "todo_task_subtasks",
                sql: Self::V4_TODO_TASK_SUBTASKS_SQL,
            },
            Migration {
                version: 5,
                name: "blocked_state_and_multi_task_bindings",
                sql: Self::V5_BLOCKED_STATE_AND_MULTI_TASK_BINDINGS_SQL,
            },
            Migration {
                version: 6,
                name: "todo_task_milestones",
                sql: Self::V6_TODO_TASK_MILESTONES_SQL,
            },
            Migration {
                version: 7,
                name: "app_settings",
                sql: Self::V7_APP_SETTINGS_SQL,
            },
        ]
    }

    pub fn migrate(conn: &mut Connection, migrations: &[Migration]) -> Result<(), StorageError> {
        for (idx, m) in migrations.iter().enumerate() {
            if m.version <= 0 {
                return Err(StorageError::InvalidMigrationOrder(format!(
                    "Migration version must be > 0: {}",
                    m.version
                )));
            }
            if idx > 0 && m.version <= migrations[idx - 1].version {
                return Err(StorageError::InvalidMigrationOrder(format!(
                    "Migrations must be strictly ascending: {} -> {}",
                    migrations[idx - 1].version,
                    m.version
                )));
            }
        }

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
            );",
        )?;

        let applied_versions: HashSet<i64> = {
            let mut stmt = conn.prepare("SELECT version FROM schema_migrations ORDER BY version ASC;")?;
            let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
            let mut set = HashSet::new();
            for r in rows {
                set.insert(r?);
            }
            set
        };

        // Idempotent column backfill for pre-existing v1 databases (must run before V5 rebuild)
        let ensure_environment_id_col = |conn: &mut Connection| -> Result<(), StorageError> {
            let has_sessions: bool = conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'agent_sessions';",
                    [],
                    |_| Ok(()),
                )
                .is_ok();
            if has_sessions {
                let mut stmt = conn.prepare("PRAGMA table_info(agent_sessions);")?;
                let col_names: HashSet<String> = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .filter_map(Result::ok)
                    .collect();
                if !col_names.contains("environment_id") {
                    conn.execute_batch(
                        "ALTER TABLE agent_sessions ADD COLUMN environment_id TEXT NULL;",
                    )?;
                }
            }
            Ok(())
        };

        for migration in migrations {
            if !applied_versions.contains(&migration.version) {
                if migration.version == 5 {
                    ensure_environment_id_col(conn)?;
                }
                let needs_fk_off = migration.sql.contains("-- REQUIRES_FK_OFF");
                if needs_fk_off {
                    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
                }
                let exec_res: Result<(), StorageError> = (|| {
                    let tx = conn
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    tx.execute_batch(migration.sql)?;
                    tx.execute(
                        "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3);",
                        params![
                            migration.version,
                            migration.name,
                            TetherTime::format_iso8601(TetherTime::now()),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(())
                })();
                if needs_fk_off {
                    let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
                }
                exec_res?;
            }
        }

        ensure_environment_id_col(conn)?;

        Ok(())
    }

    pub const V1_INITIAL_SCHEMA_SQL: &'static str = r#"
    -- 1. Projects
    CREATE TABLE IF NOT EXISTS projects (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL CHECK (length(trim(name)) > 0),
        color_or_icon TEXT NOT NULL DEFAULT 'folder',
        default_target_id TEXT NULL REFERENCES workspace_targets(id) ON DELETE SET NULL,
        pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
        post_actions_json TEXT NOT NULL DEFAULT '{"auto_open":false,"urls":[]}',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    -- 2. Workspace Targets (1:N per Project)
    CREATE TABLE IF NOT EXISTS workspace_targets (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        label TEXT NOT NULL CHECK (length(trim(label)) > 0),
        agent_type TEXT NOT NULL CHECK (agent_type IN ('antigravity', 'codex')),
        environment_mode TEXT NOT NULL CHECK (environment_mode IN ('local', 'client_ssh')),
        ssh_host TEXT NULL,
        agent_project_id TEXT NULL,
        environment_id TEXT NULL,
        workspace_path TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    -- 3. Todo Tasks (project_id NULL = Inbox)
    CREATE TABLE IF NOT EXISTS todo_tasks (
        id TEXT PRIMARY KEY,
        project_id TEXT NULL REFERENCES projects(id) ON DELETE SET NULL,
        title TEXT NOT NULL CHECK (length(trim(title)) > 0),
        description TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'backlog' CHECK (
            status IN ('backlog', 'in_progress', 'attention', 'in_review', 'done', 'archived')
        ),
        priority TEXT NOT NULL DEFAULT 'p2' CHECK (priority IN ('p0', 'p1', 'p2', 'p3')),
        tags_json TEXT NOT NULL DEFAULT '[]',
        due_at TEXT NULL,
        checklist_json TEXT NOT NULL DEFAULT '[]',
        post_actions_json TEXT NOT NULL DEFAULT '{"auto_open":false,"urls":[]}',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        completed_at TEXT NULL,
        archived_at TEXT NULL
    );

    -- 4. Agent Sessions (1:N per TodoTask; task_id NULL when unbound/wild)
    CREATE TABLE IF NOT EXISTS agent_sessions (
        id TEXT PRIMARY KEY,
        task_id TEXT NULL REFERENCES todo_tasks(id) ON DELETE SET NULL,
        target_id TEXT NULL REFERENCES workspace_targets(id) ON DELETE SET NULL,
        agent_type TEXT NOT NULL CHECK (agent_type IN ('antigravity', 'codex')),
        external_session_id TEXT NOT NULL CHECK (length(trim(external_session_id)) > 0),
        label TEXT NOT NULL DEFAULT '',
        state TEXT NOT NULL DEFAULT 'queued' CHECK (
            state IN ('queued', 'running', 'waiting_input', 'turn_done', 'failed', 'closed')
        ),
        ignored INTEGER NOT NULL DEFAULT 0 CHECK (ignored IN (0, 1)),
        extracted_urls_json TEXT NOT NULL DEFAULT '[]',
        last_hint TEXT NOT NULL DEFAULT '',
        environment_mode TEXT NULL CHECK (environment_mode IS NULL OR environment_mode IN ('local', 'client_ssh')),
        ssh_host TEXT NULL,
        workspace_path TEXT NULL,
        environment_id TEXT NULL,
        last_active_at TEXT NOT NULL,
        last_event_seq INTEGER NULL,
        last_event_ts TEXT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (agent_type, external_session_id)
    );

    -- 5. Handoff Rules (global -> project -> task -> session)
    CREATE TABLE IF NOT EXISTS handoff_rules (
        id TEXT PRIMARY KEY,
        scope TEXT NOT NULL CHECK (scope IN ('global', 'project', 'task', 'session')),
        scope_id TEXT NULL,
        trigger_event TEXT NOT NULL CHECK (
            trigger_event IN ('on_waiting_input', 'on_turn_done', 'on_all_sessions_done', 'on_session_failed')
        ),
        conditions_json TEXT NOT NULL DEFAULT '{}',
        actions_json TEXT NOT NULL DEFAULT '[]',
        enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        CHECK (
            (scope = 'global' AND scope_id IS NULL) OR
            (scope != 'global' AND scope_id IS NOT NULL AND length(trim(scope_id)) > 0)
        )
    );

    -- 6. Event Logs (audit + deduplication/idempotency)
    CREATE TABLE IF NOT EXISTS event_logs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        event_uuid TEXT NOT NULL UNIQUE,
        source TEXT NOT NULL,
        agent_type TEXT NULL CHECK (agent_type IS NULL OR agent_type IN ('antigravity', 'codex')),
        external_session_id TEXT NULL,
        event_type TEXT NOT NULL,
        idempotency_key TEXT NULL,
        payload_json TEXT NOT NULL DEFAULT '{}',
        received_at TEXT NOT NULL,
        processed_ok INTEGER NOT NULL DEFAULT 1 CHECK (processed_ok IN (0, 1)),
        error_message TEXT NULL
    );

    -- Indexes
    CREATE INDEX IF NOT EXISTS idx_workspace_targets_project_id
        ON workspace_targets(project_id);

    CREATE INDEX IF NOT EXISTS idx_todo_tasks_project_id
        ON todo_tasks(project_id);

    CREATE INDEX IF NOT EXISTS idx_todo_tasks_status
        ON todo_tasks(status);

    CREATE INDEX IF NOT EXISTS idx_todo_tasks_updated_at
        ON todo_tasks(updated_at DESC);

    CREATE INDEX IF NOT EXISTS idx_agent_sessions_task_id
        ON agent_sessions(task_id);

    CREATE INDEX IF NOT EXISTS idx_agent_sessions_target_id
        ON agent_sessions(target_id);

    CREATE INDEX IF NOT EXISTS idx_agent_sessions_state
        ON agent_sessions(state);

    CREATE INDEX IF NOT EXISTS idx_handoff_rules_scope_lookup
        ON handoff_rules(scope, scope_id, trigger_event);

    CREATE UNIQUE INDEX IF NOT EXISTS idx_handoff_rules_unique_slot
        ON handoff_rules(scope, COALESCE(scope_id, ''), trigger_event);

    CREATE INDEX IF NOT EXISTS idx_event_logs_session
        ON event_logs(agent_type, external_session_id, received_at DESC);

    CREATE UNIQUE INDEX IF NOT EXISTS idx_event_logs_idempotency
        ON event_logs(idempotency_key)
        WHERE idempotency_key IS NOT NULL;
    "#;

    pub const V2_REMINDERS_SYNC_SQL: &'static str = r#"
    -- 7. Apple Reminders Project Mappings (selected Projects synced with Reminder lists)
    CREATE TABLE IF NOT EXISTS reminders_project_mappings (
        project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
        reminder_list_id TEXT NOT NULL,
        reminder_list_name TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
        last_synced_at TEXT NULL
    );

    -- 8. Apple Reminders Task Links (bidirectional status & field reconciliation)
    CREATE TABLE IF NOT EXISTS reminders_task_links (
        task_id TEXT PRIMARY KEY REFERENCES todo_tasks(id) ON DELETE CASCADE,
        reminder_id TEXT NOT NULL UNIQUE,
        reminder_list_id TEXT NOT NULL,
        last_tether_done INTEGER NOT NULL DEFAULT 0 CHECK (last_tether_done IN (0, 1)),
        last_reminder_completed INTEGER NOT NULL DEFAULT 0 CHECK (last_reminder_completed IN (0, 1)),
        last_synced_title TEXT NOT NULL DEFAULT '',
        last_synced_at TEXT NOT NULL
    );

    CREATE INDEX IF NOT EXISTS idx_reminders_task_links_list
        ON reminders_task_links(reminder_list_id);
    "#;

    pub const V3_REMINDERS_STRICT_1_TO_1_SQL: &'static str = r#"
    -- Deduplicate any pre-existing N:1 reminder list mappings (keep earliest row per list)
    DELETE FROM reminders_project_mappings
    WHERE rowid NOT IN (
        SELECT MIN(rowid)
        FROM reminders_project_mappings
        GROUP BY reminder_list_id
    );

    -- Enforce strict 1:1 between Tether projects and Apple Reminders lists
    CREATE UNIQUE INDEX IF NOT EXISTS idx_reminders_mappings_unique_list
        ON reminders_project_mappings(reminder_list_id);
    "#;

    pub const V4_TODO_TASK_SUBTASKS_SQL: &'static str = r#"
    -- Support macOS Reminders-style subtasks: any task can be mounted under a parent task
    ALTER TABLE todo_tasks
        ADD COLUMN parent_task_id TEXT NULL REFERENCES todo_tasks(id) ON DELETE SET NULL;

    CREATE INDEX IF NOT EXISTS idx_todo_tasks_parent
        ON todo_tasks(parent_task_id);
    "#;

    pub const V5_BLOCKED_STATE_AND_MULTI_TASK_BINDINGS_SQL: &'static str = r#"
    -- REQUIRES_FK_OFF
    -- 1. Rebuild todo_tasks with 'blocked' status allowed
    CREATE TABLE todo_tasks_v5 (
        id TEXT PRIMARY KEY,
        project_id TEXT NULL REFERENCES projects(id) ON DELETE SET NULL,
        parent_task_id TEXT NULL REFERENCES todo_tasks(id) ON DELETE SET NULL,
        title TEXT NOT NULL CHECK (length(trim(title)) > 0),
        description TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL DEFAULT 'backlog' CHECK (
            status IN ('backlog', 'in_progress', 'attention', 'blocked', 'in_review', 'done', 'archived')
        ),
        priority TEXT NOT NULL DEFAULT 'p2' CHECK (priority IN ('p0', 'p1', 'p2', 'p3')),
        tags_json TEXT NOT NULL DEFAULT '[]',
        due_at TEXT NULL,
        checklist_json TEXT NOT NULL DEFAULT '[]',
        post_actions_json TEXT NOT NULL DEFAULT '{"auto_open":false,"urls":[]}',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        completed_at TEXT NULL,
        archived_at TEXT NULL
    );

    INSERT INTO todo_tasks_v5 (
        id, project_id, parent_task_id, title, description, status, priority,
        tags_json, due_at, checklist_json, post_actions_json,
        created_at, updated_at, completed_at, archived_at
    )
    SELECT
        id, project_id, parent_task_id, title, description, status, priority,
        tags_json, due_at, checklist_json, post_actions_json,
        created_at, updated_at, completed_at, archived_at
    FROM todo_tasks;

    DROP TABLE todo_tasks;
    ALTER TABLE todo_tasks_v5 RENAME TO todo_tasks;

    CREATE INDEX IF NOT EXISTS idx_todo_tasks_project_id ON todo_tasks(project_id);
    CREATE INDEX IF NOT EXISTS idx_todo_tasks_status ON todo_tasks(status);
    CREATE INDEX IF NOT EXISTS idx_todo_tasks_updated_at ON todo_tasks(updated_at DESC);
    CREATE INDEX IF NOT EXISTS idx_todo_tasks_parent ON todo_tasks(parent_task_id);

    -- 2. Rebuild agent_sessions with 'blocked' state allowed
    CREATE TABLE agent_sessions_v5 (
        id TEXT PRIMARY KEY,
        task_id TEXT NULL REFERENCES todo_tasks(id) ON DELETE SET NULL,
        target_id TEXT NULL REFERENCES workspace_targets(id) ON DELETE SET NULL,
        agent_type TEXT NOT NULL CHECK (agent_type IN ('antigravity', 'codex')),
        external_session_id TEXT NOT NULL CHECK (length(trim(external_session_id)) > 0),
        label TEXT NOT NULL DEFAULT '',
        state TEXT NOT NULL DEFAULT 'queued' CHECK (
            state IN ('queued', 'running', 'waiting_input', 'blocked', 'turn_done', 'failed', 'closed')
        ),
        ignored INTEGER NOT NULL DEFAULT 0 CHECK (ignored IN (0, 1)),
        extracted_urls_json TEXT NOT NULL DEFAULT '[]',
        last_hint TEXT NOT NULL DEFAULT '',
        environment_mode TEXT NULL CHECK (environment_mode IS NULL OR environment_mode IN ('local', 'client_ssh')),
        ssh_host TEXT NULL,
        workspace_path TEXT NULL,
        environment_id TEXT NULL,
        last_active_at TEXT NOT NULL,
        last_event_seq INTEGER NULL,
        last_event_ts TEXT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (agent_type, external_session_id)
    );

    INSERT INTO agent_sessions_v5 (
        id, task_id, target_id, agent_type, external_session_id, label, state,
        ignored, extracted_urls_json, last_hint, environment_mode, ssh_host,
        workspace_path, environment_id, last_active_at, last_event_seq,
        last_event_ts, created_at, updated_at
    )
    SELECT
        id, task_id, target_id, agent_type, external_session_id, label, state,
        ignored, extracted_urls_json, last_hint, environment_mode, ssh_host,
        workspace_path, environment_id, last_active_at, last_event_seq,
        last_event_ts, created_at, updated_at
    FROM agent_sessions;

    DROP TABLE agent_sessions;
    ALTER TABLE agent_sessions_v5 RENAME TO agent_sessions;

    CREATE INDEX IF NOT EXISTS idx_agent_sessions_task_id ON agent_sessions(task_id);
    CREATE INDEX IF NOT EXISTS idx_agent_sessions_target_id ON agent_sessions(target_id);
    CREATE INDEX IF NOT EXISTS idx_agent_sessions_state ON agent_sessions(state);

    -- 3. N:M task_session_bindings table with per-task state/hint overrides
    CREATE TABLE IF NOT EXISTS task_session_bindings (
        task_id TEXT NOT NULL REFERENCES todo_tasks(id) ON DELETE CASCADE,
        session_id TEXT NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
        state_override TEXT NULL CHECK (
            state_override IS NULL OR state_override IN ('queued', 'running', 'waiting_input', 'blocked', 'turn_done', 'failed', 'closed')
        ),
        hint_override TEXT NULL,
        ignored INTEGER NOT NULL DEFAULT 0 CHECK (ignored IN (0, 1)),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (task_id, session_id)
    );

    CREATE INDEX IF NOT EXISTS idx_task_session_bindings_session
        ON task_session_bindings(session_id);

    -- 4. Backfill existing 1:N bindings into task_session_bindings
    INSERT OR IGNORE INTO task_session_bindings (
        task_id, session_id, state_override, hint_override, ignored, created_at, updated_at
    )
    SELECT task_id, id, NULL, NULL, ignored, created_at, updated_at
    FROM agent_sessions
    WHERE task_id IS NOT NULL;
    "#;

    pub const V6_TODO_TASK_MILESTONES_SQL: &'static str = r#"
    -- Add milestone summary fields on todo_tasks so agents and humans can maintain up-to-date progress notes
    ALTER TABLE todo_tasks
        ADD COLUMN milestones TEXT NOT NULL DEFAULT '';

    ALTER TABLE todo_tasks
        ADD COLUMN milestones_updated_at TEXT NULL;
    "#;

    pub const V7_APP_SETTINGS_SQL: &'static str = r#"
    -- Key-value store for persistent app-level behavioral switches
    CREATE TABLE IF NOT EXISTS app_settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    "#;
}
