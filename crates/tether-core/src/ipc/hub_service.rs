use crate::adapters::antigravity_hooks::{
    AntigravityHooksInstallResult, AntigravityHooksInstaller, AntigravityHooksInstallerError,
    AntigravityHooksStatus,
};
use crate::adapters::codex_hooks::{CodexHooksInstallResult, CodexHooksInstaller, CodexHooksStatus};
use crate::adapters::hub::AdapterHub;
use crate::adapters::remote_bridge::{
    RemoteHostInstallResult, RemoteHostIntegrationStatus, RemoteSshBridgeInstaller,
    SshTunnelManager,
};
use crate::adapters::types::*;
use crate::adapters::window_focuser::WindowFocuser;
use crate::domain::*;
use crate::handoff::dispatcher::SessionFocuser;
use crate::handoff::executor::{HandoffExecuting, NoopHandoffExecutor};
use crate::handoff::resolver::HandoffContext;
use crate::ipc::protocol::*;
use crate::state_machine::{ActionActor, SessionStateEvent, SessionStateMachine, SessionTransitionOutcome, StateMachineError};
use crate::storage::migrator::StorageError;
use crate::storage::store::{AttachWildSessionResult, ImportTargetsResult, TetherStore};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

#[derive(Debug, Error)]
pub enum HubServiceError {
    #[error("Unknown IPC method: {0}")]
    UnknownMethod(String),
    #[error("Missing required parameter: {0}")]
    MissingParameter(&'static str),
    #[error("Invalid parameter '{0}': {1}")]
    InvalidParameter(&'static str, String),
    #[error("{entity} not found: {id}")]
    NotFound { entity: &'static str, id: String },
    #[error("{0}")]
    Storage(#[from] StorageError),
    #[error("{0}")]
    StateMachine(#[from] StateMachineError),
    #[error("{0}")]
    Validation(#[from] DomainValidationError),
    #[error("{0}")]
    Adapter(#[from] AdapterError),
    #[error("{0}")]
    CodexHooks(#[from] crate::adapters::codex_hooks::CodexHooksInstallerError),
    #[error("{0}")]
    AntigravityHooks(#[from] AntigravityHooksInstallerError),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

pub struct HubService {
    pub store: TetherStore,
    handoff_executor: Arc<dyn HandoffExecuting>,
    adapter_hub: Arc<AdapterHub>,
    session_focuser: Arc<dyn SessionFocuser>,
    cached_wild_sessions: Mutex<HashMap<SessionLookupKey, WildSession>>,
    injected_hook_signatures: Mutex<HashMap<SessionLookupKey, String>>,
    tunnel_manager: Mutex<Option<Arc<SshTunnelManager>>>,
    polling_task: Mutex<Option<JoinHandle<()>>>,
    pending_handoffs: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
    event_tx: broadcast::Sender<HubEvent>,
}

impl HubService {
    pub const PROTOCOL_VERSION: &'static str = env!("CARGO_PKG_VERSION");

    pub fn new(
        store: TetherStore,
        handoff_executor: Arc<dyn HandoffExecuting>,
        adapter_hub: Arc<AdapterHub>,
        session_focuser: Option<Arc<dyn SessionFocuser>>,
    ) -> Arc<Self> {
        let _ = store.seed_default_global_rules_if_empty(TetherTime::now());
        let focuser = session_focuser
            .unwrap_or_else(|| Arc::new(WindowFocuser::new(Arc::clone(&adapter_hub))));
        let (event_tx, _) = broadcast::channel(256);
        Arc::new(Self {
            store,
            handoff_executor,
            adapter_hub,
            session_focuser: focuser,
            cached_wild_sessions: Mutex::new(HashMap::new()),
            injected_hook_signatures: Mutex::new(HashMap::new()),
            tunnel_manager: Mutex::new(None),
            polling_task: Mutex::new(None),
            pending_handoffs: Arc::new(Mutex::new(HashMap::new())),
            event_tx,
        })
    }

    pub fn attach_tunnel_manager(&self, mgr: Arc<SshTunnelManager>) {
        *self.tunnel_manager.lock().unwrap() = Some(mgr);
    }

    pub fn tunnel_manager(&self) -> Option<Arc<SshTunnelManager>> {
        self.tunnel_manager.lock().unwrap().clone()
    }

    pub fn stop_tunnels(&self) {
        if let Some(mgr) = self.tunnel_manager() {
            mgr.stop_all();
        }
    }

    pub fn discover_known_ssh_hosts(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut hosts = Vec::new();
        let mut add = |raw: &str| {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                hosts.push(trimmed.to_string());
            }
        };
        for h in self.adapter_hub.antigravity.discover_configured_ssh_hosts() {
            add(&h);
        }
        if let Ok(targets) = self.store.list_targets(None) {
            for t in targets {
                if t.environment_mode == EnvironmentMode::ClientSsh {
                    if let Some(h) = t.ssh_host.as_deref() {
                        add(h);
                    }
                }
            }
        }
        if let Ok(sessions) = self.store.list_sessions(None) {
            for s in sessions {
                if let Some(h) = s.ssh_host.as_deref() {
                    add(h);
                }
            }
        }
        hosts
    }

    pub fn start_tunnels_for_known_hosts(&self) {
        if let Some(mgr) = self.tunnel_manager() {
            for host in self.discover_known_ssh_hosts() {
                mgr.ensure_tunnel(&host);
            }
        }
    }

    pub async fn inspect_remote_hosts(&self) -> Vec<RemoteHostIntegrationStatus> {
        let hosts = self.discover_known_ssh_hosts();
        let mgr = self.tunnel_manager();
        let installer = RemoteSshBridgeInstaller::default();
        let mut out = Vec::with_capacity(hosts.len());
        for host in hosts {
            let tinfo = mgr.as_ref().and_then(|m| m.get_tunnel_info(&host));
            let st = installer.inspect_host(&host, tinfo.as_ref()).await;
            if st.reachable && st.bridge_installed {
                if let Some(ref m) = mgr {
                    m.ensure_tunnel(&host);
                    m.nudge_host(&host);
                }
            }
            out.push(st);
        }
        out
    }

    pub async fn install_remote_host_bridge(
        &self,
        host: &str,
    ) -> Result<RemoteHostInstallResult, HubServiceError> {
        let clean = host.trim();
        if clean.is_empty() {
            return Err(HubServiceError::MissingParameter("host"));
        }
        let installer = RemoteSshBridgeInstaller::default();
        let res = installer
            .install_host(clean)
            .await
            .map_err(|msg| HubServiceError::InvalidParameter("host", msg))?;
        if let Some(mgr) = self.tunnel_manager() {
            mgr.restart_host(clean);
        }
        Ok(res)
    }

    pub fn reconnect_remote_tunnel(&self, host: &str) {
        let clean = host.trim();
        if clean.is_empty() {
            return;
        }
        if let Some(mgr) = self.tunnel_manager() {
            mgr.restart_host(clean);
        }
    }

    pub fn with_defaults(store: TetherStore) -> Arc<Self> {
        let adapter_hub = Arc::new(AdapterHub::default());
        Self::new(store, Arc::new(NoopHandoffExecutor), adapter_hub, None)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.event_tx.subscribe()
    }

    fn broadcast(&self, event: HubEvent) {
        let _ = self.event_tx.send(event);
    }

    pub async fn drain_pending_handoffs(&self) {
        loop {
            let handles: Vec<JoinHandle<()>> = {
                let mut guard = self.pending_handoffs.lock().unwrap();
                if guard.is_empty() {
                    break;
                }
                guard.drain().map(|(_, h)| h).collect()
            };
            for h in handles {
                let _ = h.await;
            }
        }
    }

    pub fn start_wild_session_polling(self: &Arc<Self>, interval_secs: f64) {
        self.stop_wild_session_polling();
        let clamped_ms = (interval_secs.max(0.2) * 1000.0) as u64;
        let weak = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
            loop {
                let Some(service) = weak.upgrade() else {
                    break;
                };
                let _ = service.refresh_wild_sessions(None).await;
                tokio::time::sleep(Duration::from_millis(clamped_ms)).await;
            }
        });
        *self.polling_task.lock().unwrap() = Some(handle);
    }

    pub fn stop_wild_session_polling(&self) {
        if let Some(handle) = self.polling_task.lock().unwrap().take() {
            handle.abort();
        }
    }

    pub async fn handle(&self, request: IpcRequest) -> IpcResponse {
        let res = match request.method.as_str() {
            "import_targets" => self.handle_import_targets(&request.params).await,
            "discover_wild_sessions" => self.handle_discover_wild_sessions(&request.params).await,
            "dispatch_session" => self.handle_dispatch_session(&request.params).await,
            "attach_wild_session" => self.handle_attach_wild_session(&request.params),
            "focus_session" => self.handle_focus_session(&request.params).await,
            "inspect_remote_hosts" => {
                let statuses = self.inspect_remote_hosts().await;
                serde_json::to_value(statuses).map_err(HubServiceError::from)
            }
            "install_remote_host" => async {
                let host = required_string("host", &request.params)?;
                let res = self.install_remote_host_bridge(&host).await?;
                Ok(serde_json::to_value(res)?)
            }
            .await,
            "reconnect_remote_tunnel" => (|| {
                let host = required_string("host", &request.params)?;
                self.reconnect_remote_tunnel(&host);
                Ok(json!({ "reconnecting": true, "host": host }))
            })(),
            _ => self.dispatch_sync(&request),
        };

        match res {
            Ok(val) => IpcResponse::success(request.id, val),
            Err(err) => IpcResponse::failure(request.id, err.to_string()),
        }
    }

    // MARK: - Wild Sessions & Polling

    pub async fn refresh_wild_sessions(
        &self,
        agent_type: Option<AgentType>,
    ) -> Result<(Vec<AgentSession>, Vec<AdapterDiscoveryWarning>), HubServiceError> {
        let (discovered_sessions, warnings) =
            self.adapter_hub.discover_wild_sessions(agent_type).await;

        // Fast sleep/wake recovery: whenever an SSH host responds to polling,
        // nudge its reverse tunnel supervisor to reconnect immediately if it was backing off.
        if let Some(mgr) = self.tunnel_manager() {
            let mut nudged = HashSet::new();
            for wild in &discovered_sessions {
                if let Some(ref host) = wild.ssh_host {
                    if nudged.insert(host.clone()) {
                        mgr.ensure_tunnel(host);
                        mgr.nudge_host(host);
                    }
                }
            }
        }

        let previous_keys: HashSet<SessionLookupKey> = self
            .cached_wild_sessions
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();

        let all_db_sessions = self.store.list_sessions(None)?;
        let mut bound_by_key: HashMap<SessionLookupKey, AgentSession> = HashMap::new();
        let mut unbound_by_key: HashMap<SessionLookupKey, AgentSession> = HashMap::new();
        for s in &all_db_sessions {
            let key = SessionLookupKey::new(s.agent_type, &s.external_session_id);
            if s.has_any_binding() {
                bound_by_key.insert(key, s.clone());
            } else {
                unbound_by_key.insert(key, s.clone());
            }
        }
        let bound_keys: HashSet<SessionLookupKey> = bound_by_key.keys().cloned().collect();

        {
            let mut cache = self.cached_wild_sessions.lock().unwrap();
            if let Some(filter) = agent_type {
                cache.retain(|k, _| k.agent_type != filter && !bound_keys.contains(k));
            } else {
                cache.clear();
            }
        }

        let mut updated_db = false;
        let mut updated_unbound_db = false;

        for wild in discovered_sessions {
            let key = wild.lookup_key();
            if !bound_keys.contains(&key) {
                if wild.state == SessionState::Closed {
                    if wild.agent_type == AgentType::Antigravity {
                        if let Some(existing_unbound) = unbound_by_key.get(&key) {
                            if existing_unbound.state != SessionState::Closed {
                                let eff_ts = existing_unbound
                                    .last_event_ts
                                    .map(|lt| wild.last_active_at.max(lt))
                                    .unwrap_or(wild.last_active_at);
                                let mut evt = SessionStateEvent::new(
                                    wild.agent_type,
                                    &wild.external_session_id,
                                    SessionState::Closed,
                                );
                                evt.hint = (!wild.last_hint.is_empty()).then(|| wild.last_hint.clone());
                                evt.environment_mode = Some(wild.environment_mode);
                                evt.ssh_host = wild.ssh_host.clone();
                                evt.workspace_path = wild.workspace_path.clone();
                                evt.event_ts = Some(eff_ts);
                                if let Ok(res) = self.store.apply_session_event(&evt, None, "ls_poll") {
                                    if matches!(
                                        res.outcome,
                                        SessionTransitionOutcome::Applied
                                            | SessionTransitionOutcome::MetadataMerged
                                    ) {
                                        updated_db = true;
                                        updated_unbound_db = true;
                                    }
                                }
                            }
                        }
                    }
                } else if unbound_by_key.get(&key).map(|s| s.state) != Some(SessionState::Closed) {
                    self.cached_wild_sessions.lock().unwrap().insert(key, wild);
                }
            } else if let Some(existing) = bound_by_key.get(&key) {
                // Backfill empty bound-session label once the agent generates a real conversation title
                if existing.label.trim().is_empty() {
                    let wt = wild.title.trim();
                    let ws_basename = wild
                        .workspace_path
                        .as_deref()
                        .and_then(|p| std::path::Path::new(p.trim_end_matches('/')).file_name())
                        .and_then(|n| n.to_str())
                        .map(str::trim);
                    if !wt.is_empty()
                        && wt != "Antigravity Session"
                        && wt != existing.external_session_id
                        && !crate::handoff::text_sanitizer::is_raw_uuid(wt)
                        && ws_basename != Some(wt)
                        && self
                            .store
                            .update_session_label(&existing.id, wt, wild.last_active_at)
                            .is_ok()
                    {
                        updated_db = true;
                        let mut he = HubEvent::new(HubEventKind::SessionUpdated);
                        he.task_id = existing.task_id.clone();
                        he.session_id = Some(existing.id.clone());
                        self.broadcast(he);
                    }
                }
                if wild.agent_type == AgentType::Antigravity
                    && (wild.is_live_rpc()
                        || wild.is_database_source()
                        || wild.state == SessionState::Closed)
                    && wild.state != existing.state
                {
                        let is_db_only = wild.is_database_source();
                        if wild.state != SessionState::Closed {
                            if let Some(last_ts) = existing.last_event_ts {
                                if is_db_only {
                                    if wild.last_active_at <= last_ts {
                                        continue;
                                    }
                                } else if wild.last_active_at < last_ts {
                                    continue;
                                }
                            }
                        }
                        let eff_ts = if wild.state == SessionState::Closed {
                            existing
                                .last_event_ts
                                .map(|lt| wild.last_active_at.max(lt))
                                .unwrap_or(wild.last_active_at)
                        } else {
                            wild.last_active_at
                        };
                        let mut evt = SessionStateEvent::new(
                            wild.agent_type,
                            &wild.external_session_id,
                            wild.state,
                        );
                        evt.preserve_blocked = matches!(
                            wild.state,
                            SessionState::TurnDone | SessionState::Running
                        );
                        evt.preserve_existing_hint_on_same_state =
                            wild.state == SessionState::TurnDone;
                        evt.hint = (!wild.last_hint.is_empty()).then(|| wild.last_hint.clone());
                        evt.environment_mode = Some(wild.environment_mode);
                        evt.ssh_host = wild.ssh_host.clone();
                        evt.workspace_path = wild.workspace_path.clone();
                        evt.event_ts = Some(eff_ts);

                        if let Ok(res) = self.store.apply_session_event(&evt, None, "ls_poll") {
                            if matches!(
                                res.outcome,
                                SessionTransitionOutcome::Applied
                                    | SessionTransitionOutcome::MetadataMerged
                            ) {
                                updated_db = true;
                                if !res.task_triggers.is_empty() {
                                    for (t, trigs) in &res.task_triggers {
                                        self.schedule_handoff(
                                            trigs.clone(),
                                            Some(res.session.clone()),
                                            Some(t.clone()),
                                            None,
                                            None,
                                        );
                                    }
                                } else if !res.fired_triggers.is_empty() {
                                    self.schedule_handoff(
                                        res.fired_triggers.clone(),
                                        Some(res.session.clone()),
                                        res.updated_task.clone(),
                                        None,
                                        None,
                                    );
                                }
                                let mut he = HubEvent::new(HubEventKind::SessionUpdated);
                                he.task_id = res
                                    .updated_task
                                    .as_ref()
                                    .map(|t| t.id.clone())
                                    .or_else(|| res.session.task_id.clone());
                                he.session_id = Some(res.session.id.clone());
                                he.project_id =
                                    res.updated_task.as_ref().and_then(|t| t.project_id.clone());
                                he.fired_triggers = res.fired_triggers;
                                self.broadcast(he);
                            }
                        }
                    }
            }
        }

        let current_keys: HashSet<SessionLookupKey> = self
            .cached_wild_sessions
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let latest_db = if updated_db {
            self.store.list_sessions(None)?
        } else {
            all_db_sessions
        };
        let merged = self.merged_wild_sessions(Some(&latest_db))?;
        if current_keys != previous_keys || updated_unbound_db {
            self.broadcast(HubEvent::new(HubEventKind::WildSessionsUpdated));
        }
        Ok((merged, warnings))
    }

    pub fn current_snapshot(&self, include_archived: bool) -> Result<HubSnapshot, HubServiceError> {
        self.build_snapshot(include_archived)
    }

    // MARK: - Typed Public API

    pub fn create_project(
        &self,
        id: Option<String>,
        name: String,
        color_or_icon: String,
        default_target_id: Option<String>,
        pinned: bool,
        post_actions: PostActions,
    ) -> Result<Project, HubServiceError> {
        let now = TetherTime::now();
        let project = Project {
            id: id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(new_uuid),
            name,
            color_or_icon,
            default_target_id,
            pinned,
            post_actions,
            created_at: now,
            updated_at: now,
        };
        let created = self.store.create_project(&project)?;
        let mut he = HubEvent::new(HubEventKind::ProjectUpdated);
        he.project_id = Some(created.id.clone());
        self.broadcast(he);
        Ok(created)
    }

    pub fn update_project(&self, mut project: Project) -> Result<Project, HubServiceError> {
        project.updated_at = TetherTime::now();
        let updated = self.store.update_project(&project)?;
        let mut he = HubEvent::new(HubEventKind::ProjectUpdated);
        he.project_id = Some(updated.id.clone());
        self.broadcast(he);
        Ok(updated)
    }

    pub fn delete_project(&self, id: &str) -> Result<(), HubServiceError> {
        self.store.delete_project(id)?;
        let mut he = HubEvent::new(HubEventKind::ProjectUpdated);
        he.project_id = Some(id.to_string());
        self.broadcast(he);
        Ok(())
    }

    pub fn upsert_target(&self, mut target: WorkspaceTarget) -> Result<WorkspaceTarget, HubServiceError> {
        let now = TetherTime::now();
        target.updated_at = now;
        let persisted = if self.store.get_target(&target.id)?.is_some() {
            self.store.update_target(&target)?
        } else {
            target.created_at = now;
            self.store.create_target(&target)?
        };
        let mut he = HubEvent::new(HubEventKind::TargetUpdated);
        he.project_id = Some(persisted.project_id.clone());
        self.broadcast(he);
        Ok(persisted)
    }

    pub fn delete_target(&self, id: &str) -> Result<(), HubServiceError> {
        self.store.delete_target(id)?;
        self.broadcast(HubEvent::new(HubEventKind::TargetUpdated));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_task(
        &self,
        id: Option<String>,
        project_id: Option<String>,
        title: String,
        description: String,
        priority: TaskPriority,
        tags: Vec<String>,
        due_at: Option<Timestamp>,
        checklist: Vec<ChecklistItem>,
        post_actions: PostActions,
    ) -> Result<TodoTask, HubServiceError> {
        let now = TetherTime::now();
        let task = TodoTask {
            id: id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(new_uuid),
            project_id,
            parent_task_id: None,
            title,
            description,
            milestones: String::new(),
            milestones_updated_at: None,
            status: TaskStatus::Backlog,
            priority,
            tags,
            due_at,
            checklist,
            post_actions,
            created_at: now,
            updated_at: now,
            completed_at: None,
            archived_at: None,
        };
        let created = self.store.create_task(&task)?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(created.id.clone());
        he.project_id = created.project_id.clone();
        self.broadcast(he);
        Ok(created)
    }

    pub fn update_task(&self, mut task: TodoTask) -> Result<TodoTask, HubServiceError> {
        task.updated_at = TetherTime::now();
        let updated = self.store.update_task(&task)?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(updated.id.clone());
        he.project_id = updated.project_id.clone();
        self.broadcast(he);
        Ok(updated)
    }

    pub fn update_task_milestones(
        &self,
        task_id: &str,
        milestones: &str,
        append: bool,
    ) -> Result<TodoTask, HubServiceError> {
        let updated =
            self.store
                .update_task_milestones(task_id, milestones, append, TetherTime::now())?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(updated.id.clone());
        he.project_id = updated.project_id.clone();
        self.broadcast(he);
        Ok(updated)
    }

    pub fn set_task_parent(
        &self,
        task_id: &str,
        parent_task_id: Option<&str>,
    ) -> Result<TodoTask, HubServiceError> {
        let updated = self
            .store
            .set_task_parent(task_id, parent_task_id, TetherTime::now())?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(updated.id.clone());
        he.project_id = updated.project_id.clone();
        self.broadcast(he);
        Ok(updated)
    }

    pub fn delete_task(&self, id: &str) -> Result<(), HubServiceError> {
        self.store.delete_task(id)?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(id.to_string());
        self.broadcast(he);
        Ok(())
    }

    pub fn mark_task_done(
        &self,
        task_id: &str,
        actor: ActionActor,
    ) -> Result<TodoTask, HubServiceError> {
        let updated = self.store.mark_task_done(task_id, actor, TetherTime::now())?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(updated.id.clone());
        he.project_id = updated.project_id.clone();
        self.broadcast(he);
        Ok(updated)
    }

    pub fn reopen_task(
        &self,
        task_id: &str,
        actor: ActionActor,
    ) -> Result<TodoTask, HubServiceError> {
        let updated = self.store.reopen_task(task_id, actor, TetherTime::now())?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(updated.id.clone());
        he.project_id = updated.project_id.clone();
        self.broadcast(he);
        Ok(updated)
    }

    pub fn archive_task(
        &self,
        task_id: &str,
        actor: ActionActor,
    ) -> Result<TodoTask, HubServiceError> {
        let updated = self.store.archive_task(task_id, actor, TetherTime::now())?;
        let mut he = HubEvent::new(HubEventKind::TaskUpdated);
        he.task_id = Some(updated.id.clone());
        he.project_id = updated.project_id.clone();
        self.broadcast(he);
        Ok(updated)
    }

    pub fn toggle_session_ignored(
        &self,
        session_id: &str,
        ignored: bool,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), HubServiceError> {
        self.toggle_session_ignored_for_task(session_id, None, ignored)
    }

    pub fn toggle_session_ignored_for_task(
        &self,
        session_id: &str,
        task_id: Option<&str>,
        ignored: bool,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), HubServiceError> {
        let (session, updated_task, triggers) = self.store.set_session_ignored_for_task(
            session_id,
            task_id,
            ignored,
            TetherTime::now(),
        )?;
        if !triggers.is_empty() {
            if let Some(ref task) = updated_task {
                let active: Vec<AgentSession> = self
                    .store
                    .list_sessions(Some(&task.id))?
                    .into_iter()
                    .filter(|s| !s.ignored)
                    .collect();
                let rep = select_representative_session(&active, &triggers);
                self.schedule_handoff(
                    triggers.clone(),
                    rep,
                    Some(task.clone()),
                    Some(active),
                    None,
                );
            }
        }
        let mut he = HubEvent::new(HubEventKind::SessionIgnoredChanged);
        he.task_id = task_id.map(str::to_string).or_else(|| session.task_id.clone());
        he.session_id = Some(session.id.clone());
        he.project_id = updated_task.as_ref().and_then(|t| t.project_id.clone());
        he.fired_triggers = triggers.clone();
        self.broadcast(he);
        Ok((session, updated_task, triggers))
    }

    pub fn bind_session(
        &self,
        session_id: &str,
        to_task_id: &str,
    ) -> Result<(AgentSession, Option<TodoTask>), HubServiceError> {
        let bound = self
            .store
            .bind_session_with_recompute(session_id, to_task_id, TetherTime::now())?;
        self.cached_wild_sessions.lock().unwrap().remove(&SessionLookupKey::new(
            bound.session.agent_type,
            &bound.session.external_session_id,
        ));

        if !bound.previous_task_fired_triggers.is_empty() {
            if let Some(ref prev_task) = bound.previous_task {
                let prev_sessions: Vec<AgentSession> = self
                    .store
                    .list_sessions(Some(&prev_task.id))?
                    .into_iter()
                    .filter(|s| !s.ignored)
                    .collect();
                let rep = select_representative_session(
                    &prev_sessions,
                    &bound.previous_task_fired_triggers,
                );
                self.schedule_handoff(
                    bound.previous_task_fired_triggers.clone(),
                    rep,
                    Some(prev_task.clone()),
                    Some(prev_sessions),
                    None,
                );
                let mut he = HubEvent::new(HubEventKind::TaskUpdated);
                he.task_id = Some(prev_task.id.clone());
                he.project_id = prev_task.project_id.clone();
                he.fired_triggers = bound.previous_task_fired_triggers.clone();
                self.broadcast(he);
            }
        }

        if !bound.target_task_fired_triggers.is_empty() && !bound.session.ignored {
            if let Some(ref target_task) = bound.target_task {
                let target_sessions: Vec<AgentSession> = self
                    .store
                    .list_sessions(Some(&target_task.id))?
                    .into_iter()
                    .filter(|s| !s.ignored)
                    .collect();
                self.schedule_handoff(
                    bound.target_task_fired_triggers.clone(),
                    Some(bound.session.clone()),
                    Some(target_task.clone()),
                    Some(target_sessions),
                    None,
                );
            }
        }

        let task = match bound.target_task {
            Some(t) => Some(t),
            None => self.store.get_task(to_task_id)?,
        };
        let mut he = HubEvent::new(HubEventKind::SessionBound);
        he.task_id = Some(to_task_id.to_string());
        he.session_id = Some(bound.session.id.clone());
        he.project_id = task.as_ref().and_then(|t| t.project_id.clone());
        he.fired_triggers = bound.target_task_fired_triggers;
        self.broadcast(he);
        Ok((bound.session, task))
    }

    pub fn unbind_session(
        &self,
        session_id: &str,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), HubServiceError> {
        self.unbind_session_from_task(session_id, None)
    }

    pub fn unbind_session_from_task(
        &self,
        session_id: &str,
        task_id: Option<&str>,
    ) -> Result<(AgentSession, Option<TodoTask>, Vec<HandoffTrigger>), HubServiceError> {
        let prev_task_id = task_id
            .map(str::to_string)
            .or_else(|| self.store.get_session(session_id).ok().flatten().and_then(|s| s.task_id));
        let (session, updated_task, triggers) =
            self.store
                .unbind_session_from_task(session_id, task_id, TetherTime::now())?;
        if !triggers.is_empty() {
            if let Some(ref task) = updated_task {
                let remaining: Vec<AgentSession> = self
                    .store
                    .list_sessions(Some(&task.id))?
                    .into_iter()
                    .filter(|s| !s.ignored)
                    .collect();
                let rep = select_representative_session(&remaining, &triggers);
                self.schedule_handoff(
                    triggers.clone(),
                    rep,
                    Some(task.clone()),
                    Some(remaining),
                    None,
                );
            }
        }
        let mut he = HubEvent::new(HubEventKind::SessionUnbound);
        he.task_id = prev_task_id;
        he.session_id = Some(session.id.clone());
        he.project_id = updated_task.as_ref().and_then(|t| t.project_id.clone());
        he.fired_triggers = triggers.clone();
        self.broadcast(he);
        Ok((session, updated_task, triggers))
    }

    pub fn rename_session(
        &self,
        session_id: &str,
        label: &str,
    ) -> Result<AgentSession, HubServiceError> {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Err(HubServiceError::MissingParameter("label"));
        }
        let session = self
            .store
            .update_session_label(session_id, trimmed, TetherTime::now())?;
        let mut he = HubEvent::new(HubEventKind::SessionUpdated);
        he.task_id = session.task_id.clone();
        he.session_id = Some(session.id.clone());
        self.broadcast(he);
        Ok(session)
    }

    pub fn upsert_rule(&self, mut rule: HandoffRule) -> Result<HandoffRule, HubServiceError> {
        rule.updated_at = TetherTime::now();
        let persisted = self.store.upsert_rule(&rule)?;
        self.broadcast(HubEvent::new(HubEventKind::RuleUpdated));
        Ok(persisted)
    }

    pub fn delete_rule(&self, id: &str) -> Result<(), HubServiceError> {
        self.store.delete_rule(id)?;
        self.broadcast(HubEvent::new(HubEventKind::RuleUpdated));
        Ok(())
    }

    pub fn install_codex_hooks(
        &self,
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> Result<CodexHooksInstallResult, HubServiceError> {
        Ok(self
            .adapter_hub
            .install_codex_hooks(hooks_path, tether_binary_path, TetherTime::now())?)
    }

    pub fn codex_hooks_status(
        &self,
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> CodexHooksStatus {
        CodexHooksInstaller::inspect_status(hooks_path, tether_binary_path)
    }

    pub fn install_antigravity_hooks(
        &self,
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> Result<AntigravityHooksInstallResult, AntigravityHooksInstallerError> {
        AntigravityHooksInstaller::install_now(hooks_path, tether_binary_path)
    }

    pub fn antigravity_hooks_status(
        &self,
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> AntigravityHooksStatus {
        AntigravityHooksInstaller::inspect_status(hooks_path, tether_binary_path)
    }

    pub async fn discover_targets_preview(
        &self,
        agent_type: Option<AgentType>,
    ) -> (Vec<DiscoveredTarget>, Vec<AdapterDiscoveryWarning>) {
        self.adapter_hub.discover_targets(agent_type).await
    }

    pub async fn import_targets(
        &self,
        agent_type: Option<AgentType>,
        into_project_id: Option<&str>,
        create_projects: bool,
        explicit_targets: Option<Vec<DiscoveredTarget>>,
    ) -> Result<(ImportTargetsResult, Vec<AdapterDiscoveryWarning>), HubServiceError> {
        let (discovered, warnings) = match explicit_targets {
            Some(list) => (list, Vec::new()),
            None => self.adapter_hub.discover_targets(agent_type).await,
        };
        let imported = self.store.import_discovered_targets(
            &discovered,
            into_project_id,
            create_projects,
            TetherTime::now(),
        )?;
        if imported.created_project_count > 0 {
            self.broadcast(HubEvent::new(HubEventKind::ProjectUpdated));
        }
        if imported.created_target_count > 0 {
            self.broadcast(HubEvent::new(HubEventKind::TargetUpdated));
        }
        Ok((imported, warnings))
    }

    pub async fn dispatch_session(
        &self,
        task_id: &str,
        target_id: Option<&str>,
        prompt: Option<&str>,
        label: Option<&str>,
        actor: ActionActor,
    ) -> Result<(AgentSession, TodoTask, WorkspaceTarget), HubServiceError> {
        if actor != ActionActor::Human {
            return Err(StateMachineError::HumanOnlyActionRequired.into());
        }
        let initial_task = self
            .store
            .get_task(task_id)?
            .ok_or_else(|| StorageError::NotFound {
                entity: "TodoTask",
                id: task_id.to_string(),
            })?;
        if initial_task.status == TaskStatus::Archived {
            return Err(StateMachineError::CannotDispatchToArchivedTask.into());
        }

        let target = if let Some(tid) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.store
                .get_target(tid)?
                .ok_or_else(|| StorageError::NotFound {
                    entity: "WorkspaceTarget",
                    id: tid.to_string(),
                })?
        } else if let Some(pid) = initial_task.project_id.as_deref() {
            let proj = self.store.get_project(pid)?;
            if let Some(dtid) = proj.and_then(|p| p.default_target_id) {
                if let Some(dt) = self.store.get_target(&dtid)? {
                    dt
                } else {
                    self.store
                        .list_targets(Some(pid))?
                        .into_iter()
                        .next()
                        .ok_or_else(|| HubServiceError::NotFound {
                            entity: "WorkspaceTarget",
                            id: format!("default for project {pid}"),
                        })?
                }
            } else {
                self.store
                    .list_targets(Some(pid))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| HubServiceError::NotFound {
                        entity: "WorkspaceTarget",
                        id: format!("default for project {pid}"),
                    })?
            }
        } else {
            return Err(HubServiceError::MissingParameter("target_id"));
        };

        let resolved_prompt = prompt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if initial_task.description.trim().is_empty() {
                    initial_task.title.clone()
                } else {
                    format!("{}\n\n{}", initial_task.title, initial_task.description)
                }
            });
        let explicit_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let dispatch_req = SessionDispatchRequest {
            task: initial_task.clone(),
            target: target.clone(),
            prompt: resolved_prompt,
            // Only forward an explicit user-provided label as the remote conversation title;
            // leaving it empty lets Antigravity auto-generate a topic title from the prompt
            // instead of stamping the workspace target name (e.g. "repo (SSH: host)").
            label: explicit_label.clone().unwrap_or_default(),
        };
        let dispatch_res = self.adapter_hub.dispatch_session(&dispatch_req).await?;

        let now = TetherTime::now();
        let mut new_sess = AgentSession::new(target.agent_type, &dispatch_res.external_session_id);
        new_sess.task_id = Some(initial_task.id.clone());
        new_sess.target_id = Some(target.id.clone());
        new_sess.label = explicit_label.unwrap_or_default();
        new_sess.state = dispatch_res.initial_state;
        new_sess.last_hint = dispatch_res.hint;
        new_sess.environment_mode = Some(dispatch_res.environment_mode);
        new_sess.ssh_host = dispatch_res.ssh_host;
        new_sess.workspace_path = dispatch_res.workspace_path;
        new_sess.environment_id = target.environment_id.clone();
        new_sess.last_active_at = now;
        new_sess.created_at = now;
        new_sess.updated_at = now;

        let (persisted_sess, persisted_task) =
            self.store
                .dispatch_session(&initial_task.id, &new_sess, actor, now)?;
        self.cached_wild_sessions.lock().unwrap().remove(&SessionLookupKey::new(
            target.agent_type,
            &dispatch_res.external_session_id,
        ));

        let mut he_bound = HubEvent::new(HubEventKind::SessionBound);
        he_bound.task_id = Some(persisted_task.id.clone());
        he_bound.session_id = Some(persisted_sess.id.clone());
        he_bound.project_id = persisted_task.project_id.clone();
        self.broadcast(he_bound);

        let mut he_task = HubEvent::new(HubEventKind::TaskUpdated);
        he_task.task_id = Some(persisted_task.id.clone());
        he_task.project_id = persisted_task.project_id.clone();
        self.broadcast(he_task);

        Ok((persisted_sess, persisted_task, target))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn attach_wild_session(
        &self,
        session_id: Option<&str>,
        agent_type: Option<AgentType>,
        external_session_id: Option<&str>,
        to_task_id: Option<&str>,
        new_task_title: Option<&str>,
        new_task_project_id: Option<&str>,
        new_task_description: &str,
        new_task_priority: TaskPriority,
        new_task_tags: &[String],
        label: Option<&str>,
        target_id: Option<&str>,
        workspace_path: Option<&str>,
        ssh_host: Option<&str>,
        environment_mode: Option<EnvironmentMode>,
    ) -> Result<AttachWildSessionResult, HubServiceError> {
        let clean_sid = session_id.map(str::trim).filter(|s| !s.is_empty());
        let clean_ext = external_session_id.map(str::trim).filter(|s| !s.is_empty());
        let clean_label = label.map(str::trim).filter(|s| !s.is_empty());

        let mut resolved: Option<AgentSession> = None;
        if let Some(sid) = clean_sid {
            if let Some(db_sess) = self.store.get_session(sid)? {
                resolved = Some(db_sess);
            } else if let Some(wild) = self
                .cached_wild_sessions
                .lock()
                .unwrap()
                .values()
                .find(|w| w.id == sid)
                .cloned()
            {
                resolved = Some(wild.to_agent_session());
            }
        }
        if resolved.is_none() {
            if let (Some(at), Some(ext)) = (agent_type, clean_ext) {
                let key = SessionLookupKey::new(at, ext);
                if let Some(db_sess) = self.store.get_session_by_external(at, ext)? {
                    resolved = Some(db_sess);
                } else if let Some(wild) = self.cached_wild_sessions.lock().unwrap().get(&key).cloned() {
                    resolved = Some(wild.to_agent_session());
                } else {
                    let mut s = AgentSession::new(at, ext);
                    s.label = clean_label.unwrap_or("").to_string();
                    s.state = SessionState::TurnDone;
                    resolved = Some(s);
                }
            }
        }

        let mut base = resolved.ok_or_else(|| HubServiceError::NotFound {
            entity: "WildSession",
            id: clean_sid.or(clean_ext).unwrap_or("unknown").to_string(),
        })?;
        let clean_tid = to_task_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(target_tid) = clean_tid {
            if base.is_bound_to(target_tid) {
                return Err(StorageError::SessionAlreadyBound {
                    session_id: base.id.clone(),
                    task_id: target_tid.to_string(),
                }
                .into());
            }
        }

        if let Some(l) = clean_label {
            base.label = l.to_string();
        }
        if let Some(tid) = target_id.map(str::trim).filter(|s| !s.is_empty()) {
            base.target_id = Some(tid.to_string());
        }
        if let Some(ws) = workspace_path.map(str::trim).filter(|s| !s.is_empty()) {
            base.workspace_path = Some(ws.to_string());
        }
        if let Some(ssh) = ssh_host.map(str::trim).filter(|s| !s.is_empty()) {
            base.ssh_host = Some(ssh.to_string());
        }
        if let Some(mode) = environment_mode {
            base.environment_mode = Some(mode);
        }

        let clean_title = new_task_title.map(str::trim).filter(|s| !s.is_empty());
        let clean_pid = new_task_project_id.map(str::trim).filter(|s| !s.is_empty());

        if clean_tid.is_none() && clean_title.is_none() && base.label.is_empty() {
            return Err(HubServiceError::MissingParameter("task_id or title"));
        }

        let attached = self.store.attach_wild_session(
            &base,
            clean_tid,
            clean_title,
            clean_pid,
            new_task_description,
            new_task_priority,
            new_task_tags,
            TetherTime::now(),
        )?;

        self.cached_wild_sessions.lock().unwrap().remove(&SessionLookupKey::new(
            attached.session.agent_type,
            &attached.session.external_session_id,
        ));

        if !attached.fired_triggers.is_empty() {
            self.schedule_handoff(
                attached.fired_triggers.clone(),
                Some(attached.session.clone()),
                Some(attached.task.clone()),
                None,
                None,
            );
        }

        let mut he_bound = HubEvent::new(HubEventKind::SessionBound);
        he_bound.task_id = Some(attached.task.id.clone());
        he_bound.session_id = Some(attached.session.id.clone());
        he_bound.project_id = attached.task.project_id.clone();
        he_bound.fired_triggers = attached.fired_triggers.clone();
        self.broadcast(he_bound);

        if attached.created_task {
            let mut he_task = HubEvent::new(HubEventKind::TaskUpdated);
            he_task.task_id = Some(attached.task.id.clone());
            he_task.project_id = attached.task.project_id.clone();
            self.broadcast(he_task);
        }

        Ok(attached)
    }

    pub async fn focus_session(
        &self,
        session_id: Option<&str>,
        agent_type: Option<AgentType>,
        external_session_id: Option<&str>,
        target_id: Option<&str>,
    ) -> Result<(bool, AgentSession), HubServiceError> {
        let clean_sid = session_id.map(str::trim).filter(|s| !s.is_empty());
        let clean_ext = external_session_id.map(str::trim).filter(|s| !s.is_empty());

        let mut resolved: Option<AgentSession> = None;
        let mut cached_wild: Option<WildSession> = None;

        if let Some(sid) = clean_sid {
            if let Some(db_sess) = self.store.get_session(sid)? {
                resolved = Some(db_sess);
            } else if let Some(wild) = self
                .cached_wild_sessions
                .lock()
                .unwrap()
                .values()
                .find(|w| w.id == sid)
                .cloned()
            {
                resolved = Some(wild.to_agent_session());
                cached_wild = Some(wild);
            }
        }
        if resolved.is_none() {
            if let (Some(at), Some(ext)) = (agent_type, clean_ext) {
                let key = SessionLookupKey::new(at, ext);
                if let Some(db_sess) = self.store.get_session_by_external(at, ext)? {
                    resolved = Some(db_sess);
                } else if let Some(wild) = self.cached_wild_sessions.lock().unwrap().get(&key).cloned() {
                    resolved = Some(wild.to_agent_session());
                    cached_wild = Some(wild);
                }
            }
        }

        let session = resolved.ok_or_else(|| HubServiceError::NotFound {
            entity: "AgentSession",
            id: clean_sid.or(clean_ext).unwrap_or("unknown").to_string(),
        })?;
        if cached_wild.is_none() {
            cached_wild = self
                .cached_wild_sessions
                .lock()
                .unwrap()
                .get(&SessionLookupKey::new(
                    session.agent_type,
                    &session.external_session_id,
                ))
                .cloned();
        }

        let explicit_tid = target_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(session.target_id.as_deref());

        let target: Option<WorkspaceTarget> = if let Some(tid) = explicit_tid {
            self.store.get_target(tid)?
        } else if let Some(wild) = cached_wild.filter(|w| w.environment_id.as_deref().is_some_and(|s| !s.is_empty())) {
            let mut wt = WorkspaceTarget::new(
                wild.agent_project_id.clone().unwrap_or_default(),
                wild.title.clone(),
                wild.agent_type,
                wild.environment_mode,
            );
            wt.ssh_host = wild.ssh_host;
            wt.agent_project_id = wild.agent_project_id;
            wt.environment_id = wild.environment_id;
            wt.workspace_path = wild.workspace_path.unwrap_or_default();
            Some(wt)
        } else {
            None
        };

        let focused = self.session_focuser.focus(&session, target.as_ref()).await;
        Ok((focused, session))
    }

    // MARK: - Sync IPC Dispatch

    fn dispatch_sync(&self, request: &IpcRequest) -> Result<Value, HubServiceError> {
        let params = &request.params;
        match request.method.as_str() {
            "ping" => Ok(json!({
                "version": Self::PROTOCOL_VERSION,
                "pid": std::process::id() as i64
            })),

            "ingest_hook_event" | "hook_event" => self.handle_ingest_hook_event(params),
            "mcp_get_session_context" => self.handle_mcp_get_session_context(params),
            "mcp_list_todos" => self.handle_mcp_list_todos(params),
            "mcp_bind_session" => self.handle_mcp_bind_session(params),
            "mcp_report_status" => self.handle_mcp_report_status(params),
            "mcp_update_milestones" => self.handle_mcp_update_milestones(params),

            "get_snapshot" => {
                let include_archived = params
                    .get("include_archived")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                Ok(serde_json::to_value(self.build_snapshot(include_archived)?)?)
            }

            "create_project" => self.handle_create_project(params),
            "update_project" => self.handle_update_project(params),
            "delete_project" => {
                let id = required_string("id", params)?;
                self.delete_project(&id)?;
                Ok(json!({ "deleted": true, "id": id }))
            }

            "upsert_target" => self.handle_upsert_target(params),
            "delete_target" => {
                let id = required_string("id", params)?;
                self.delete_target(&id)?;
                Ok(json!({ "deleted": true, "id": id }))
            }

            "create_todo" => self.handle_create_todo(params),
            "update_todo" => self.handle_update_todo(params),
            "delete_todo" => {
                let id = required_string("id", params)?;
                self.delete_task(&id)?;
                Ok(json!({ "deleted": true, "id": id }))
            }

            "mark_done" => {
                let task_id = required_string("task_id", params)?;
                let actor = parse_action_actor(
                    params.get("actor").and_then(Value::as_str),
                    ActionActor::Human,
                )?;
                let updated = self.mark_task_done(&task_id, actor)?;
                Ok(serde_json::to_value(updated)?)
            }

            "reopen_task" | "reopen_todo" => {
                let task_id = required_string("task_id", params)?;
                let actor = parse_action_actor(
                    params.get("actor").and_then(Value::as_str),
                    ActionActor::Human,
                )?;
                let updated = self.reopen_task(&task_id, actor)?;
                Ok(serde_json::to_value(updated)?)
            }

            "archive_task" | "archive_todo" => {
                let task_id = required_string("task_id", params)?;
                let actor = parse_action_actor(
                    params.get("actor").and_then(Value::as_str),
                    ActionActor::Human,
                )?;
                let updated = self.archive_task(&task_id, actor)?;
                Ok(serde_json::to_value(updated)?)
            }

            "toggle_session_ignored" => {
                let session_id = required_string("session_id", params)?;
                let task_id = opt_trimmed_str(params.get("task_id"));
                let ignored = params
                    .get("ignored")
                    .and_then(Value::as_bool)
                    .ok_or(HubServiceError::MissingParameter("ignored"))?;
                let (session, task, triggers) = self.toggle_session_ignored_for_task(
                    &session_id,
                    task_id.as_deref(),
                    ignored,
                )?;
                Ok(json!({
                    "session": session,
                    "task": task,
                    "fired_triggers": triggers
                }))
            }

            "bind_session" => {
                let session_id = required_string("session_id", params)?;
                let task_id = required_string("task_id", params)?;
                let (session, task) = self.bind_session(&session_id, &task_id)?;
                Ok(json!({
                    "session": session,
                    "task": task
                }))
            }

            "unbind_session" => {
                let session_id = required_string("session_id", params)?;
                let task_id = opt_trimmed_str(params.get("task_id"));
                let (session, _, _) =
                    self.unbind_session_from_task(&session_id, task_id.as_deref())?;
                Ok(serde_json::to_value(session)?)
            }

            "rename_session" => {
                let session_id = required_string("session_id", params)?;
                let label = required_string("label", params)?;
                let session = self.rename_session(&session_id, &label)?;
                Ok(serde_json::to_value(session)?)
            }

            "upsert_handoff_rule" | "upsert_rule" => self.handle_upsert_handoff_rule(params),
            "delete_handoff_rule" | "delete_rule" => {
                let id = required_string("id", params)?;
                self.delete_rule(&id)?;
                Ok(json!({ "deleted": true, "id": id }))
            }

            "install_codex_hooks" => {
                let hooks_path = opt_trimmed_str(params.get("hooks_path"));
                let bin_path = opt_trimmed_str(params.get("tether_binary_path"));
                let res = self.install_codex_hooks(hooks_path.as_deref(), bin_path.as_deref())?;
                Ok(serde_json::to_value(res)?)
            }

            "codex_hooks_status" => {
                let hooks_path = opt_trimmed_str(params.get("hooks_path"));
                let bin_path = opt_trimmed_str(params.get("tether_binary_path"));
                let st = self.codex_hooks_status(hooks_path.as_deref(), bin_path.as_deref());
                Ok(serde_json::to_value(st)?)
            }

            "install_antigravity_hooks" => {
                let hooks_path = opt_trimmed_str(params.get("hooks_path"));
                let bin_path = opt_trimmed_str(params.get("tether_binary_path"));
                let res = self.install_antigravity_hooks(hooks_path.as_deref(), bin_path.as_deref())?;
                Ok(serde_json::to_value(res)?)
            }

            "antigravity_hooks_status" => {
                let hooks_path = opt_trimmed_str(params.get("hooks_path"));
                let bin_path = opt_trimmed_str(params.get("tether_binary_path"));
                let st = self.antigravity_hooks_status(hooks_path.as_deref(), bin_path.as_deref());
                Ok(serde_json::to_value(st)?)
            }

            "get_app_settings" => Ok(json!({
                "ai_notification_summary": self.store.is_ai_notification_summary_enabled()
            })),

            "set_app_settings" => {
                if let Some(enabled) = params
                    .get("ai_notification_summary")
                    .and_then(Value::as_bool)
                {
                    self.store.set_ai_notification_summary_enabled(enabled)?;
                }
                Ok(json!({
                    "ai_notification_summary": self.store.is_ai_notification_summary_enabled()
                }))
            }

            other => Err(HubServiceError::UnknownMethod(other.to_string())),
        }
    }

    // MARK: - Hook & MCP Handlers

    fn handle_ingest_hook_event(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let agent_type = parse_agent_type(params.get("agent_type").and_then(Value::as_str))?;
        let event_name = required_string("event_name", params)?;
        let external_session_id = required_string("external_session_id", params)?;
        let target_state = map_hook_event_name(&event_name)?;

        let cwd = opt_trimmed_str(params.get("cwd").or_else(|| params.get("workspace_path")));
        let ssh_host = opt_trimmed_str(params.get("ssh_host"));
        let explicit_mode =
            parse_opt_environment_mode(params.get("environment_mode").and_then(Value::as_str))?;
        let environment_mode = explicit_mode.or_else(|| {
            if ssh_host.is_some() {
                Some(EnvironmentMode::ClientSsh)
            } else if cwd.is_some() {
                Some(EnvironmentMode::Local)
            } else {
                None
            }
        });

        let hint = opt_trimmed_str(params.get("hint"));
        let last_msg = params
            .get("last_assistant_message")
            .or_else(|| params.get("turn_done_output_text"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let explicit_urls = get_str_vec(params.get("urls"));
        let event_id = opt_trimmed_str(params.get("event_id"));
        let idem_key = opt_trimmed_str(params.get("idempotency_key"));
        let event_seq = params.get("event_seq").and_then(Value::as_i64);
        let event_ts = params
            .get("event_ts")
            .or_else(|| params.get("timestamp"))
            .and_then(|v| parse_opt_date(Some(v)).ok().flatten());

        let payload_json = match params.get("raw_payload") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(other) => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_string()),
            None => serde_json::to_string(params).unwrap_or_else(|_| "{}".to_string()),
        };

        let mut evt = SessionStateEvent::new(agent_type, external_session_id.clone(), target_state);
        evt.preserve_blocked =
            hook_event_preserves_blocked(&event_name, params, &payload_json);
        evt.preserve_existing_hint_on_same_state = target_state == SessionState::TurnDone;
        evt.hint = hint;
        evt.extracted_urls = explicit_urls;
        evt.turn_done_output_text = last_msg;
        evt.environment_mode = environment_mode;
        evt.ssh_host = ssh_host;
        evt.workspace_path = cwd;
        evt.event_seq = event_seq;
        evt.event_ts = event_ts;
        evt.event_id = event_id.clone();
        evt.idempotency_key = idem_key.clone();
        evt.payload_json = payload_json;

        let result = self.store.apply_session_event(&evt, None, "hook")?;

        if matches!(
            result.outcome,
            SessionTransitionOutcome::Applied
                | SessionTransitionOutcome::CreatedStub
                | SessionTransitionOutcome::MetadataMerged
        ) {
            let dedup_id = event_id.or(idem_key);
            if !result.task_triggers.is_empty() {
                for (t, trigs) in &result.task_triggers {
                    self.schedule_handoff(
                        trigs.clone(),
                        Some(result.session.clone()),
                        Some(t.clone()),
                        None,
                        dedup_id.clone(),
                    );
                }
            } else if !result.fired_triggers.is_empty() {
                self.schedule_handoff(
                    result.fired_triggers.clone(),
                    Some(result.session.clone()),
                    result.updated_task.clone(),
                    None,
                    dedup_id,
                );
            }
            let mut he = HubEvent::new(HubEventKind::SessionUpdated);
            he.task_id = result
                .updated_task
                .as_ref()
                .map(|t| t.id.clone())
                .or_else(|| result.session.task_id.clone());
            he.session_id = Some(result.session.id.clone());
            he.project_id = result.updated_task.as_ref().and_then(|t| t.project_id.clone());
            he.fired_triggers = result.fired_triggers.clone();
            self.broadcast(he);
        }

        // Build Tether binding context for AI auto-awareness on SessionStart / UserPromptSubmit / PreInvocation
        let tether_context = self.build_hook_context_payload(
            agent_type,
            &external_session_id,
            &event_name,
            &result.session,
        );

        Ok(json!({
            "outcome": result.outcome.as_str(),
            "session": result.session,
            "task": result.updated_task,
            "tasks": result.updated_tasks,
            "fired_triggers": result.fired_triggers,
            "tether_context": tether_context
        }))
    }

    fn build_hook_context_payload(
        &self,
        agent_type: AgentType,
        external_session_id: &str,
        event_name: &str,
        session: &AgentSession,
    ) -> Value {
        let norm_evt = event_name.trim().to_ascii_lowercase();
        let is_injectable_event = matches!(
            norm_evt.as_str(),
            "sessionstart"
                | "session_start"
                | "userpromptsubmit"
                | "user_prompt_submit"
                | "preinvocation"
                | "pre_invocation"
        );
        let context_info = self.build_session_context_data(Some(session));
        let bound = context_info
            .get("bound")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let prompt = context_info
            .get("context_prompt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !is_injectable_event || prompt.is_empty() {
            return json!({
                "bound": bound,
                "should_inject": false,
                "context_prompt": null,
                "bound_tasks": context_info.get("bound_tasks").cloned().unwrap_or_else(|| json!([]))
            });
        }
        let signature = context_info
            .get("signature")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        // For Antigravity, systemMessage persists in trajectory across turns, so only inject
        // when the binding/settings signature changes (or on SessionStart).
        // For Codex, UserPromptSubmit additionalContext is per-turn, so inject on every UserPromptSubmit/SessionStart.
        let should_inject = if agent_type == AgentType::Antigravity {
            let key = SessionLookupKey::new(agent_type, external_session_id);
            let mut sigs = self.injected_hook_signatures.lock().unwrap();
            let is_session_start = matches!(norm_evt.as_str(), "sessionstart" | "session_start");
            let changed = sigs.get(&key).map(String::as_str) != Some(signature.as_str());
            if is_session_start || changed {
                sigs.insert(key, signature);
                true
            } else {
                false
            }
        } else {
            true
        };

        json!({
            "bound": bound,
            "should_inject": should_inject && !prompt.is_empty(),
            "context_prompt": prompt,
            "bound_tasks": context_info.get("bound_tasks").cloned().unwrap_or_else(|| json!([]))
        })
    }

    fn build_session_context_data(&self, session: Option<&AgentSession>) -> Value {
        let Some(sess) = session else {
            return json!({
                "bound": false,
                "session": null,
                "bound_tasks": [],
                "context_prompt": "",
                "signature": ""
            });
        };

        let projects_by_id: HashMap<String, String> = self
            .store
            .list_projects(true)
            .unwrap_or_default()
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();

        let mut bound_tasks_json = Vec::new();
        let mut sig_parts = Vec::new();
        let mut task_lines = Vec::new();

        for b in &sess.task_bindings {
            let Ok(Some(task)) = self.store.get_task(&b.task_id) else {
                continue;
            };
            if task.status == TaskStatus::Archived {
                continue;
            }
            let proj_name = task
                .project_id
                .as_deref()
                .and_then(|pid| projects_by_id.get(pid))
                .cloned();
            let eff_state = b.state_override.unwrap_or(sess.state);
            let eff_hint = b
                .hint_override
                .as_deref()
                .filter(|h| !h.is_empty())
                .unwrap_or(&sess.last_hint);

            sig_parts.push(format!(
                "{}:{}:{}",
                task.id,
                task.status.as_str(),
                eff_state.as_str()
            ));
            let proj_tag = proj_name
                .as_deref()
                .map(|n| format!(" [{n}]"))
                .unwrap_or_default();
            let ms_preview = task.milestones.trim();
            let ms_suffix = if ms_preview.is_empty() {
                String::new()
            } else {
                let single_line = ms_preview.replace('\n', " / ");
                let clipped: String = single_line.chars().take(120).collect();
                let ell = if single_line.chars().count() > 120 { "…" } else { "" };
                format!(" milestones=\"{clipped}{ell}\"")
            };
            task_lines.push(format!(
                "- task_id=\"{}\" title=\"{}\"{} status={} priority={}{}",
                task.id,
                task.title,
                proj_tag,
                task.status.as_str(),
                task.priority.as_str(),
                ms_suffix
            ));

            bound_tasks_json.push(json!({
                "id": task.id,
                "title": task.title,
                "description": task.description,
                "milestones": task.milestones,
                "milestones_updated_at": task.milestones_updated_at.map(TetherTime::format_iso8601),
                "status": task.status.as_str(),
                "priority": task.priority.as_str(),
                "project_id": task.project_id,
                "project_name": proj_name,
                "tags": task.tags,
                "checklist": task.checklist,
                "effective_session_state": eff_state.as_str(),
                "effective_hint": eff_hint,
                "ignored": b.ignored,
                "has_independent_override": b.state_override.is_some()
            }));
        }

        let bound = !bound_tasks_json.is_empty();
        let ai_notif_summary = self.store.is_ai_notification_summary_enabled();
        let multi_hint = if bound_tasks_json.len() > 1 {
            " Multiple tasks share this conversation: pass `task_id` or `task_updates` in `tether_report_status` / `tether_update_milestones` to update tasks independently; omit `task_id` in `tether_report_status` to update all of them together."
        } else {
            ""
        };
        let notif_summary_suffix = if ai_notif_summary {
            " Before finishing your final response (or when pausing for human input/approval), call `tether_report_status` with `state` (\"turn_done\", \"waiting_input\", \"blocked\", or \"failed\") and a concise 1-sentence plain-text `hint` (no markdown/XML) summarizing the outcome or decision needed so Tether's desktop notification is immediately human-readable."
        } else {
            ""
        };
        let context_prompt = if bound {
            format!(
                "[Tether Bound Session] This conversation (agent_type=\"{}\", external_session_id=\"{}\") is tracked in Tether and bound to:\n{}\nYou can call MCP tools `tether_report_status` (states: running, waiting_input, blocked, turn_done, failed — note: 'done' is human-only), `tether_update_milestones`, or `tether_get_session_context` to inspect/update task progress. Use state=\"blocked\" with a short `hint` when waiting long-term on external results (CI, training jobs, reviews) so Tether distinguishes it from active work and preserves it after your reply ends. Use `tether_update_milestones` (or pass `milestones` in `tether_report_status`) to write or revise the task's milestone summary (`milestones`): do NOT wait until the entire task is finished, and do NOT update on every minor step — update primarily at meaningful milestones (e.g. root cause confirmed, design/plan decided, key implementation/experiment results landed, PR/verification ready) so the user always sees a crisp up-to-date milestone record.{}{}",
                sess.agent_type.as_str(),
                sess.external_session_id,
                task_lines.join("\n"),
                multi_hint,
                notif_summary_suffix
            )
        } else if ai_notif_summary {
            format!(
                "[Tether Notification Summary] This conversation (agent_type=\"{}\", external_session_id=\"{}\") is monitored by Tether for desktop notifications. Before finishing your final response (or pausing for human input/approval), call MCP tool `tether_report_status` with `external_session_id=\"{}\"`, `agent_type=\"{}\"`, `state` (\"turn_done\", \"waiting_input\", or \"failed\"), a concise 1-sentence plain-text `hint` (no markdown/XML) summarizing what you completed or need from the user, and an optional short `label` describing the topic.",
                sess.agent_type.as_str(),
                sess.external_session_id,
                sess.external_session_id,
                sess.agent_type.as_str(),
            )
        } else {
            String::new()
        };

        let signature = if bound {
            sig_parts.push(format!("notif_summary={ai_notif_summary}"));
            sig_parts.join("|")
        } else if ai_notif_summary {
            "unbound|notif_summary=true".to_string()
        } else {
            String::new()
        };

        json!({
            "bound": bound,
            "session": sess,
            "bound_tasks": bound_tasks_json,
            "context_prompt": context_prompt,
            "signature": signature
        })
    }

    fn handle_mcp_get_session_context(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let external_session_id = required_string("external_session_id", params)?;
        let agent_type_opt = params
            .get("agent_type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| parse_agent_type(Some(raw)))
            .transpose()?;

        let found_session = if let Some(at) = agent_type_opt {
            self.store
                .get_session_by_external(at, &external_session_id)?
        } else {
            self.store
                .get_session_by_external(AgentType::Antigravity, &external_session_id)?
                .or(self
                    .store
                    .get_session_by_external(AgentType::Codex, &external_session_id)?)
        };

        let mut data = self.build_session_context_data(found_session.as_ref());
        if let Some(obj) = data.as_object_mut() {
            obj.remove("signature");
        }
        Ok(data)
    }

    fn handle_mcp_list_todos(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let project_filter = opt_trimmed_str(params.get("project"));
        let include_done = params
            .get("include_done")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let projects = self.store.list_projects(true)?;
        let projects_by_id: HashMap<String, Project> = projects
            .iter()
            .map(|p| (p.id.clone(), p.clone()))
            .collect();

        let mut resolved_project_id: Option<String> = None;
        if let Some(ref pf) = project_filter {
            if let Some(by_id) = projects_by_id.get(pf) {
                resolved_project_id = Some(by_id.id.clone());
            } else if let Some(by_name) = projects.iter().find(|p| p.name.eq_ignore_ascii_case(pf)) {
                resolved_project_id = Some(by_name.id.clone());
            } else {
                return Ok(json!({ "todos": [] }));
            }
        }

        let tasks = self
            .store
            .list_tasks(resolved_project_id.as_deref(), false, None, false)?;
        let filtered: Vec<TodoTask> = if include_done {
            tasks
        } else {
            tasks
                .into_iter()
                .filter(|t| !t.status.is_terminal())
                .collect()
        };

        let all_sessions = self.store.list_sessions(None)?;
        let mut sessions_by_task: HashMap<String, Vec<AgentSession>> = HashMap::new();
        for s in all_sessions {
            if let Some(ref tid) = s.task_id {
                sessions_by_task.entry(tid.clone()).or_default().push(s);
            }
        }

        let mut items = Vec::with_capacity(filtered.len());
        for task in filtered {
            let ts = sessions_by_task.get(&task.id).map(Vec::as_slice).unwrap_or(&[]);
            let proj_name = task
                .project_id
                .as_deref()
                .and_then(|pid| projects_by_id.get(pid))
                .map(|p| p.name.clone());
            items.push(json!({
                "id": task.id,
                "title": task.title,
                "milestones": task.milestones,
                "milestones_updated_at": task.milestones_updated_at.map(TetherTime::format_iso8601),
                "status": task.status.as_str(),
                "priority": task.priority.as_str(),
                "project_id": task.project_id,
                "project_name": proj_name,
                "tags": task.tags,
                "session_count": ts.len() as i64,
                "active_session_count": ts.iter().filter(|s| !s.ignored).count() as i64
            }));
        }

        Ok(json!({ "todos": items }))
    }

    fn handle_mcp_bind_session(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let task_id_or_title = required_string("task_id_or_title", params)?;
        let external_session_id = required_string("external_session_id", params)?;
        let agent_type = parse_agent_type(params.get("agent_type").and_then(Value::as_str))?;
        let workspace_path = opt_trimmed_str(params.get("workspace_path"));
        let ssh_host = opt_trimmed_str(params.get("ssh_host"));
        let environment_id = opt_trimmed_str(params.get("environment_id"));
        let explicit_mode =
            parse_opt_environment_mode(params.get("environment_mode").and_then(Value::as_str))?;
        let label = opt_trimmed_str(params.get("label"));
        let project_name = opt_trimmed_str(params.get("project_name"));

        let target_task = if let Some(direct) = self.store.get_task(&task_id_or_title)? {
            if direct.status == TaskStatus::Archived {
                return Err(StorageError::CannotBindToArchivedTask { task_id: direct.id }.into());
            }
            direct
        } else {
            let all_tasks = self.store.list_tasks(None, false, None, false)?;
            let projects = self.store.list_projects(true)?;
            let project_ids_for_name: Option<HashSet<String>> = project_name.as_deref().map(|pn| {
                projects
                    .iter()
                    .filter(|p| p.name.eq_ignore_ascii_case(pn))
                    .map(|p| p.id.clone())
                    .collect()
            });

            let candidates: Vec<TodoTask> = all_tasks
                .into_iter()
                .filter(|t| {
                    if !t.title.eq_ignore_ascii_case(&task_id_or_title) {
                        return false;
                    }
                    if let Some(ref allowed) = project_ids_for_name {
                        t.project_id.as_deref().is_some_and(|pid| allowed.contains(pid))
                    } else {
                        true
                    }
                })
                .collect();

            candidates
                .iter()
                .find(|t| !t.status.is_terminal())
                .or_else(|| candidates.first())
                .cloned()
                .ok_or_else(|| HubServiceError::NotFound {
                    entity: "TodoTask",
                    id: task_id_or_title.clone(),
                })?
        };

        let now = TetherTime::now();
        let explicit_event_ts = parse_opt_date(params.get("event_ts"))?;
        let event_ts = explicit_event_ts.or_else(|| (agent_type == AgentType::Antigravity).then_some(now));
        let inferred_mode = explicit_mode.or_else(|| {
            if ssh_host.is_some() {
                Some(EnvironmentMode::ClientSsh)
            } else if workspace_path.is_some() {
                Some(EnvironmentMode::Local)
            } else {
                None
            }
        });

        let upsert_res = if let Some(mut existing) =
            self.store
                .get_session_by_external(agent_type, &external_session_id)?
        {
            if !existing.task_ids.iter().any(|id| id == &target_task.id) {
                existing.task_ids.push(target_task.id.clone());
            }
            if existing.task_id.is_none() {
                existing.task_id = Some(target_task.id.clone());
            }
            if let Some(l) = label {
                existing.label = l;
            }
            if let Some(ws) = workspace_path {
                existing.workspace_path = Some(ws);
            }
            if let Some(ssh) = ssh_host {
                existing.ssh_host = Some(ssh);
            }
            if let Some(eid) = environment_id {
                existing.environment_id = Some(eid);
            }
            if let Some(m) = inferred_mode {
                existing.environment_mode = Some(m);
            }
            if (explicit_event_ts.is_some() || existing.last_event_ts.is_none()) && event_ts.is_some()
            {
                existing.last_event_ts = event_ts;
            }
            existing.last_active_at = now;
            existing.updated_at = now;
            self.store
                .upsert_session_with_recompute(&existing, true, now)?
        } else {
            let mut new_sess = AgentSession::new(agent_type, &external_session_id);
            new_sess.task_id = Some(target_task.id.clone());
            new_sess.task_ids = vec![target_task.id.clone()];
            new_sess.label = label.unwrap_or_default();
            new_sess.state = SessionState::Running;
            new_sess.environment_mode = inferred_mode;
            new_sess.ssh_host = ssh_host;
            new_sess.workspace_path = workspace_path;
            new_sess.environment_id = environment_id;
            new_sess.last_active_at = now;
            new_sess.last_event_ts = event_ts;
            new_sess.created_at = now;
            new_sess.updated_at = now;
            self.store
                .upsert_session_with_recompute(&new_sess, true, now)?
        };

        let persisted = upsert_res.session;
        let updated_task = match upsert_res.target_task {
            Some(t) => Some(t),
            None => self.store.get_task(&target_task.id)?,
        };
        self.cached_wild_sessions.lock().unwrap().remove(&SessionLookupKey::new(
            persisted.agent_type,
            &persisted.external_session_id,
        ));

        if !upsert_res.previous_task_fired_triggers.is_empty() {
            if let Some(ref prev_task) = upsert_res.previous_task {
                let prev_sessions: Vec<AgentSession> = self
                    .store
                    .list_sessions(Some(&prev_task.id))?
                    .into_iter()
                    .filter(|s| !s.ignored)
                    .collect();
                let rep = select_representative_session(
                    &prev_sessions,
                    &upsert_res.previous_task_fired_triggers,
                );
                self.schedule_handoff(
                    upsert_res.previous_task_fired_triggers.clone(),
                    rep,
                    Some(prev_task.clone()),
                    Some(prev_sessions),
                    None,
                );
                let mut he = HubEvent::new(HubEventKind::TaskUpdated);
                he.task_id = Some(prev_task.id.clone());
                he.project_id = prev_task.project_id.clone();
                he.fired_triggers = upsert_res.previous_task_fired_triggers.clone();
                self.broadcast(he);
            }
        }

        if !upsert_res.target_task_fired_triggers.is_empty() && !persisted.ignored {
            if let Some(ref rt) = updated_task {
                let target_sessions: Vec<AgentSession> = self
                    .store
                    .list_sessions(Some(&rt.id))?
                    .into_iter()
                    .filter(|s| !s.ignored)
                    .collect();
                self.schedule_handoff(
                    upsert_res.target_task_fired_triggers.clone(),
                    Some(persisted.clone()),
                    Some(rt.clone()),
                    Some(target_sessions),
                    None,
                );
            }
        }

        let mut he = HubEvent::new(HubEventKind::SessionBound);
        he.task_id = Some(target_task.id.clone());
        he.session_id = Some(persisted.id.clone());
        he.project_id = target_task.project_id.clone();
        he.fired_triggers = upsert_res.target_task_fired_triggers.clone();
        self.broadcast(he);

        Ok(json!({
            "session": persisted,
            "task": updated_task,
            "fired_triggers": upsert_res.target_task_fired_triggers
        }))
    }

    fn resolve_task_id_or_title(&self, raw: &str) -> Result<String, HubServiceError> {
        if let Some(direct) = self.store.get_task(raw)? {
            return Ok(direct.id);
        }
        let all_tasks = self.store.list_tasks(None, false, None, false)?;
        let candidates: Vec<TodoTask> = all_tasks
            .into_iter()
            .filter(|t| t.title.eq_ignore_ascii_case(raw))
            .collect();
        candidates
            .iter()
            .find(|t| !t.status.is_terminal())
            .or_else(|| candidates.first())
            .map(|t| t.id.clone())
            .ok_or_else(|| HubServiceError::NotFound {
                entity: "TodoTask",
                id: raw.to_string(),
            })
    }

    fn handle_mcp_report_status(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let external_session_id = required_string("external_session_id", params)?;
        let agent_type = parse_agent_type(params.get("agent_type").and_then(Value::as_str))?;

        let workspace_path = opt_trimmed_str(params.get("workspace_path"));
        let ssh_host = opt_trimmed_str(params.get("ssh_host"));
        let explicit_mode =
            parse_opt_environment_mode(params.get("environment_mode").and_then(Value::as_str))?;
        let environment_mode = explicit_mode.or_else(|| {
            if ssh_host.is_some() {
                Some(EnvironmentMode::ClientSsh)
            } else if workspace_path.is_some() {
                Some(EnvironmentMode::Local)
            } else {
                None
            }
        });
        let event_id = opt_trimmed_str(params.get("event_id"));
        let idem_key = opt_trimmed_str(params.get("idempotency_key"));
        let event_ts = parse_opt_date(params.get("event_ts"))?.unwrap_or_else(TetherTime::now);
        let payload_json = serde_json::to_string(params).unwrap_or_else(|_| "{}".to_string());

        // Batch per-task updates mode: task_updates: [{ task_id, state, hint?, urls? }]
        if let Some(updates_arr) = params.get("task_updates").and_then(Value::as_array) {
            if updates_arr.is_empty() {
                return Err(HubServiceError::InvalidParameter(
                    "task_updates",
                    "task_updates must not be empty".to_string(),
                ));
            }
            let mut results_json = Vec::new();
            let mut updated_tasks = Vec::new();
            let mut all_triggers = Vec::new();
            let mut latest_session: Option<AgentSession> = None;

            for (idx, item) in updates_arr.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    return Err(HubServiceError::InvalidParameter(
                        "task_updates",
                        "Each entry must be a JSON object".to_string(),
                    ));
                };
                let task_ref = required_string("task_id", obj)?;
                let resolved_tid = self.resolve_task_id_or_title(&task_ref)?;
                let state_raw = required_string("state", obj)?;
                let validated_state =
                    SessionStateMachine::validate_agent_reported_session_state(&state_raw)?;
                let item_milestones = obj.get("milestones").and_then(Value::as_str);
                let item_ms_append = parse_milestones_mode(
                    obj.get("milestones_mode")
                        .or_else(|| params.get("milestones_mode"))
                        .and_then(Value::as_str),
                )?;

                let mut evt = SessionStateEvent::new(
                    agent_type,
                    external_session_id.clone(),
                    validated_state,
                );
                evt.target_task_id = Some(resolved_tid.clone());
                evt.hint = opt_trimmed_str(obj.get("hint")).or_else(|| opt_trimmed_str(params.get("hint")));
                evt.extracted_urls = {
                    let mut u = get_str_vec(params.get("urls"));
                    u.extend(get_str_vec(obj.get("urls")));
                    u
                };
                evt.environment_mode = environment_mode;
                evt.ssh_host = ssh_host.clone();
                evt.workspace_path = workspace_path.clone();
                evt.event_ts = Some(event_ts);
                evt.event_id = event_id.as_ref().map(|e| format!("{e}:{idx}"));
                evt.idempotency_key = idem_key.as_ref().map(|k| format!("{k}:{idx}"));
                evt.payload_json = payload_json.clone();

                let mut res = self.store.apply_session_event(&evt, None, "mcp")?;
                if let Some(ms_text) = item_milestones {
                    let updated_ms_task =
                        self.update_task_milestones(&resolved_tid, ms_text, item_ms_append)?;
                    res.updated_task = Some(updated_ms_task);
                }
                if matches!(
                    res.outcome,
                    SessionTransitionOutcome::Applied
                        | SessionTransitionOutcome::CreatedStub
                        | SessionTransitionOutcome::MetadataMerged
                ) {
                    for (t, trigs) in &res.task_triggers {
                        self.schedule_handoff(
                            trigs.clone(),
                            Some(res.session.clone()),
                            Some(t.clone()),
                            None,
                            evt.event_id.clone().or(evt.idempotency_key.clone()),
                        );
                    }
                    let mut he = HubEvent::new(HubEventKind::SessionUpdated);
                    he.task_id = res.updated_task.as_ref().map(|t| t.id.clone());
                    he.session_id = Some(res.session.id.clone());
                    he.project_id = res.updated_task.as_ref().and_then(|t| t.project_id.clone());
                    he.fired_triggers = res.fired_triggers.clone();
                    self.broadcast(he);
                }
                for tr in &res.fired_triggers {
                    if !all_triggers.contains(tr) {
                        all_triggers.push(*tr);
                    }
                }
                if let Some(t) = res.updated_task.clone() {
                    updated_tasks.push(t);
                }
                latest_session = Some(res.session.clone());
                results_json.push(json!({
                    "outcome": res.outcome.as_str(),
                    "task": res.updated_task,
                    "fired_triggers": res.fired_triggers
                }));
            }

            return Ok(json!({
                "outcome": "applied",
                "session": latest_session,
                "task": updated_tasks.first(),
                "tasks": updated_tasks,
                "results": results_json,
                "fired_triggers": all_triggers
            }));
        }

        let state_raw = required_string("state", params)?;
        let validated_state = SessionStateMachine::validate_agent_reported_session_state(&state_raw)?;

        let target_task_id = match opt_trimmed_str(
            params
                .get("task_id")
                .or_else(|| params.get("task_id_or_title")),
        ) {
            Some(raw_tid) => Some(self.resolve_task_id_or_title(&raw_tid)?),
            None => None,
        };

        let milestones_opt = params.get("milestones").and_then(Value::as_str);
        let milestones_append =
            parse_milestones_mode(params.get("milestones_mode").and_then(Value::as_str))?;

        let hint = opt_trimmed_str(params.get("hint"));
        let label = opt_trimmed_str(params.get("label"));
        let urls = get_str_vec(params.get("urls"));

        let mut evt = SessionStateEvent::new(agent_type, external_session_id, validated_state);
        evt.target_task_id = target_task_id.clone();
        evt.label = label;
        evt.hint = hint;
        evt.extracted_urls = urls;
        evt.environment_mode = environment_mode;
        evt.ssh_host = ssh_host;
        evt.workspace_path = workspace_path;
        evt.event_ts = Some(event_ts);
        evt.event_id = event_id.clone();
        evt.idempotency_key = idem_key.clone();
        evt.payload_json = payload_json;

        let mut result = self.store.apply_session_event(&evt, None, "mcp")?;

        if let Some(ms_text) = milestones_opt {
            let ms_target_tid = if let Some(tid) = target_task_id {
                tid
            } else {
                self.resolve_single_active_bound_task_id(&result.session)?
            };
            let updated_ms_task =
                self.update_task_milestones(&ms_target_tid, ms_text, milestones_append)?;
            if result
                .updated_task
                .as_ref()
                .is_none_or(|t| t.id == updated_ms_task.id)
            {
                result.updated_task = Some(updated_ms_task.clone());
            }
            if let Some(slot) = result
                .updated_tasks
                .iter_mut()
                .find(|t| t.id == updated_ms_task.id)
            {
                *slot = updated_ms_task;
            } else {
                result.updated_tasks.push(updated_ms_task);
            }
        }

        if matches!(
            result.outcome,
            SessionTransitionOutcome::Applied
                | SessionTransitionOutcome::CreatedStub
                | SessionTransitionOutcome::MetadataMerged
        ) {
            let dedup_id = event_id.or(idem_key);
            if !result.task_triggers.is_empty() {
                for (t, trigs) in &result.task_triggers {
                    self.schedule_handoff(
                        trigs.clone(),
                        Some(result.session.clone()),
                        Some(t.clone()),
                        None,
                        dedup_id.clone(),
                    );
                }
            } else if !result.fired_triggers.is_empty() {
                self.schedule_handoff(
                    result.fired_triggers.clone(),
                    Some(result.session.clone()),
                    result.updated_task.clone(),
                    None,
                    dedup_id,
                );
            }
            let mut he = HubEvent::new(HubEventKind::SessionUpdated);
            he.task_id = result
                .updated_task
                .as_ref()
                .map(|t| t.id.clone())
                .or_else(|| result.session.task_id.clone());
            he.session_id = Some(result.session.id.clone());
            he.project_id = result.updated_task.as_ref().and_then(|t| t.project_id.clone());
            he.fired_triggers = result.fired_triggers.clone();
            self.broadcast(he);
        }

        Ok(json!({
            "outcome": result.outcome.as_str(),
            "session": result.session,
            "task": result.updated_task,
            "tasks": result.updated_tasks,
            "fired_triggers": result.fired_triggers
        }))
    }

    fn resolve_single_active_bound_task_id(
        &self,
        session: &AgentSession,
    ) -> Result<String, HubServiceError> {
        let mut active_ids = Vec::new();
        for b in &session.task_bindings {
            if let Some(t) = self.store.get_task(&b.task_id)? {
                if t.status != TaskStatus::Archived {
                    active_ids.push(t.id);
                }
            }
        }
        if active_ids.is_empty() {
            if let Some(ref tid) = session.task_id {
                if let Some(t) = self.store.get_task(tid)? {
                    if t.status != TaskStatus::Archived {
                        active_ids.push(t.id);
                    }
                }
            }
        }
        match active_ids.len() {
            1 => Ok(active_ids.remove(0)),
            0 => Err(HubServiceError::InvalidParameter(
                "task_id",
                "Session is not bound to any active task; pass 'task_id' explicitly or bind the session first.".to_string(),
            )),
            _ => Err(HubServiceError::InvalidParameter(
                "task_id",
                "Multiple tasks are bound to this session; pass 'task_id' explicitly to specify which task's milestones to update.".to_string(),
            )),
        }
    }

    fn handle_mcp_update_milestones(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let milestones = params
            .get("milestones")
            .and_then(Value::as_str)
            .ok_or(HubServiceError::MissingParameter("milestones"))?;
        let append = parse_milestones_mode(params.get("mode").and_then(Value::as_str))?;

        let explicit_task_ref = opt_trimmed_str(
            params
                .get("task_id")
                .or_else(|| params.get("task_id_or_title")),
        );
        let resolved_tid = if let Some(raw_tid) = explicit_task_ref {
            self.resolve_task_id_or_title(&raw_tid)?
        } else if let Some(ext_id) = opt_trimmed_str(params.get("external_session_id")) {
            let agent_type_opt = params
                .get("agent_type")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|raw| parse_agent_type(Some(raw)))
                .transpose()?;
            let found_session = if let Some(at) = agent_type_opt {
                self.store.get_session_by_external(at, &ext_id)?
            } else {
                self.store
                    .get_session_by_external(AgentType::Antigravity, &ext_id)?
                    .or(self.store.get_session_by_external(AgentType::Codex, &ext_id)?)
            };
            let Some(sess) = found_session else {
                return Err(HubServiceError::NotFound {
                    entity: "AgentSession",
                    id: ext_id,
                });
            };
            self.resolve_single_active_bound_task_id(&sess)?
        } else {
            return Err(HubServiceError::MissingParameter("task_id"));
        };

        let updated = self.update_task_milestones(&resolved_tid, milestones, append)?;
        Ok(json!({
            "updated": true,
            "mode": if append { "append" } else { "replace" },
            "task": updated
        }))
    }

    // MARK: - CRUD Handlers

    fn handle_create_project(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let name = required_string("name", params)?;
        let id = opt_trimmed_str(params.get("id"));
        let icon = opt_trimmed_str(params.get("color_or_icon")).unwrap_or_else(|| "folder".to_string());
        let default_target_id = opt_trimmed_str(params.get("default_target_id"));
        let pinned = params.get("pinned").and_then(Value::as_bool).unwrap_or(false);
        let post_actions = match params.get("post_actions") {
            Some(v) => serde_json::from_value(v.clone())?,
            None => PostActions::default(),
        };
        let created = self.create_project(id, name, icon, default_target_id, pinned, post_actions)?;
        Ok(serde_json::to_value(created)?)
    }

    fn handle_update_project(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let id = required_string("id", params)?;
        let mut project = self
            .store
            .get_project(&id)?
            .ok_or_else(|| HubServiceError::NotFound {
                entity: "Project",
                id: id.clone(),
            })?;
        if let Some(name) = opt_trimmed_str(params.get("name")) {
            project.name = name;
        }
        if let Some(icon) = opt_trimmed_str(params.get("color_or_icon")) {
            project.color_or_icon = icon;
        }
        if let Some(tv) = params.get("default_target_id") {
            project.default_target_id = if tv.is_null() {
                None
            } else {
                opt_trimmed_str(Some(tv))
            };
        }
        if let Some(pinned) = params.get("pinned").and_then(Value::as_bool) {
            project.pinned = pinned;
        }
        if let Some(pa) = params.get("post_actions") {
            project.post_actions = serde_json::from_value(pa.clone())?;
        }
        let updated = self.update_project(project)?;
        Ok(serde_json::to_value(updated)?)
    }

    fn handle_upsert_target(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let id = opt_trimmed_str(params.get("id"));
        let now = TetherTime::now();

        if let Some(ref tid) = id {
            if let Some(mut existing) = self.store.get_target(tid)? {
                if let Some(pid) = opt_trimmed_str(params.get("project_id")) {
                    existing.project_id = pid;
                }
                if let Some(label) = opt_trimmed_str(params.get("label")) {
                    existing.label = label;
                }
                if let Some(ar) = params.get("agent_type").and_then(Value::as_str) {
                    existing.agent_type = parse_agent_type(Some(ar))?;
                }
                if let Some(mr) = params.get("environment_mode").and_then(Value::as_str) {
                    existing.environment_mode = parse_environment_mode(Some(mr))?;
                }
                if let Some(v) = params.get("ssh_host") {
                    existing.ssh_host = if v.is_null() { None } else { opt_trimmed_str(Some(v)) };
                }
                if let Some(v) = params.get("agent_project_id") {
                    existing.agent_project_id = if v.is_null() { None } else { opt_trimmed_str(Some(v)) };
                }
                if let Some(v) = params.get("environment_id") {
                    existing.environment_id = if v.is_null() { None } else { opt_trimmed_str(Some(v)) };
                }
                if let Some(v) = params.get("workspace_path") {
                    if v.is_null() {
                        existing.workspace_path.clear();
                    } else if let Some(s) = v.as_str() {
                        existing.workspace_path = s.trim().to_string();
                    }
                }
                existing.updated_at = now;
                let updated = self.store.update_target(&existing)?;
                let mut he = HubEvent::new(HubEventKind::TargetUpdated);
                he.project_id = Some(updated.project_id.clone());
                self.broadcast(he);
                return Ok(serde_json::to_value(updated)?);
            }
        }

        let project_id = required_string("project_id", params)?;
        let label = required_string("label", params)?;
        let agent_type = parse_agent_type(params.get("agent_type").and_then(Value::as_str))?;
        let env_mode =
            parse_environment_mode(params.get("environment_mode").and_then(Value::as_str))?;
        let target = WorkspaceTarget {
            id: id.unwrap_or_else(new_uuid),
            project_id,
            label,
            agent_type,
            environment_mode: env_mode,
            ssh_host: opt_trimmed_str(params.get("ssh_host")),
            agent_project_id: opt_trimmed_str(params.get("agent_project_id")),
            environment_id: opt_trimmed_str(params.get("environment_id")),
            workspace_path: opt_trimmed_str(params.get("workspace_path")).unwrap_or_default(),
            created_at: now,
            updated_at: now,
        };
        let created = self.store.create_target(&target)?;
        let mut he = HubEvent::new(HubEventKind::TargetUpdated);
        he.project_id = Some(created.project_id.clone());
        self.broadcast(he);
        Ok(serde_json::to_value(created)?)
    }

    fn handle_create_todo(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let title = required_string("title", params)?;
        let id = opt_trimmed_str(params.get("id"));
        let project_id = opt_trimmed_str(params.get("project_id"));
        let description = params
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let milestones = params
            .get("milestones")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let priority = parse_priority(params.get("priority").and_then(Value::as_str))?
            .unwrap_or(TaskPriority::P2);
        let tags = get_str_vec(params.get("tags"));
        let due_at = parse_opt_date(params.get("due_at"))?;
        let checklist = match params.get("checklist") {
            Some(v) => serde_json::from_value(v.clone())?,
            None => Vec::new(),
        };
        let post_actions = match params.get("post_actions") {
            Some(v) => serde_json::from_value(v.clone())?,
            None => PostActions::default(),
        };
        let mut created = self.create_task(
            id,
            project_id,
            title,
            description,
            priority,
            tags,
            due_at,
            checklist,
            post_actions,
        )?;
        if let Some(ms) = milestones {
            created = self.update_task_milestones(&created.id, &ms, false)?;
        }
        Ok(serde_json::to_value(created)?)
    }

    fn handle_update_todo(&self, params: &Map<String, Value>) -> Result<Value, HubServiceError> {
        let id = required_string("id", params)?;
        let mut task = self
            .store
            .get_task(&id)?
            .ok_or_else(|| HubServiceError::NotFound {
                entity: "TodoTask",
                id: id.clone(),
            })?;
        if let Some(pv) = params.get("project_id") {
            task.project_id = if pv.is_null() {
                None
            } else {
                opt_trimmed_str(Some(pv))
            };
        }
        if let Some(title) = opt_trimmed_str(params.get("title")) {
            task.title = title;
        }
        if let Some(desc) = params.get("description").and_then(Value::as_str) {
            task.description = desc.to_string();
        }
        if let Some(ms) = params.get("milestones").and_then(Value::as_str) {
            task.milestones = ms.trim().to_string();
        }
        if let Some(pr) = params.get("priority").and_then(Value::as_str) {
            if let Some(p) = parse_priority(Some(pr))? {
                task.priority = p;
            }
        }
        if params.get("tags").is_some_and(Value::is_array) {
            task.tags = get_str_vec(params.get("tags"));
        }
        if let Some(dv) = params.get("due_at") {
            task.due_at = if dv.is_null() {
                None
            } else {
                parse_opt_date(Some(dv))?
            };
        }
        if let Some(cv) = params.get("checklist") {
            task.checklist = serde_json::from_value(cv.clone())?;
        }
        if let Some(pa) = params.get("post_actions") {
            task.post_actions = serde_json::from_value(pa.clone())?;
        }
        let updated = self.update_task(task)?;
        Ok(serde_json::to_value(updated)?)
    }

    fn handle_upsert_handoff_rule(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let scope_raw = required_string("scope", params)?;
        let scope = HandoffScope::parse(&scope_raw).ok_or_else(|| {
            HubServiceError::InvalidParameter(
                "scope",
                "Must be global, project, task, or session".to_string(),
            )
        })?;
        let trigger_raw = required_string("trigger_event", params)?;
        let trigger = HandoffTrigger::from_alias(&trigger_raw).ok_or_else(|| {
            HubServiceError::InvalidParameter(
                "trigger_event",
                format!("Unsupported trigger: {trigger_raw}"),
            )
        })?;
        let id = opt_trimmed_str(params.get("id")).unwrap_or_else(new_uuid);
        let scope_id = opt_trimmed_str(params.get("scope_id"));
        let conditions = match params.get("conditions") {
            Some(v) => serde_json::from_value(v.clone())?,
            None => HandoffConditions::default(),
        };
        let actions = match params.get("actions") {
            Some(v) => serde_json::from_value(v.clone())?,
            None => Vec::new(),
        };
        let enabled = params
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let now = TetherTime::now();
        let rule = HandoffRule {
            id,
            scope,
            scope_id,
            trigger_event: trigger,
            conditions,
            actions,
            enabled,
            created_at: now,
            updated_at: now,
        };
        let persisted = self.upsert_rule(rule)?;
        Ok(serde_json::to_value(persisted)?)
    }

    // MARK: - Async IPC Handlers

    async fn handle_import_targets(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let filter_agent = match params.get("agent_type").and_then(Value::as_str) {
            Some(raw) => Some(parse_agent_type(Some(raw))?),
            None => None,
        };
        let into_project_id = opt_trimmed_str(params.get("project_id"));
        let create_projects = params
            .get("create_projects")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let explicit_targets: Option<Vec<DiscoveredTarget>> = match params.get("targets") {
            Some(v) => Some(serde_json::from_value(v.clone())?),
            None => None,
        };
        let (imported, warnings) = self
            .import_targets(
                filter_agent,
                into_project_id.as_deref(),
                create_projects,
                explicit_targets,
            )
            .await?;
        Ok(json!({
            "projects": imported.projects,
            "targets": imported.targets,
            "created_projects": imported.created_project_count as i64,
            "created_targets": imported.created_target_count as i64,
            "warnings": warnings
        }))
    }

    async fn handle_discover_wild_sessions(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let filter_agent = match params.get("agent_type").and_then(Value::as_str) {
            Some(raw) => Some(parse_agent_type(Some(raw))?),
            None => None,
        };
        let (wild_sessions, warnings) = self.refresh_wild_sessions(filter_agent).await?;
        Ok(json!({
            "wild_sessions": wild_sessions,
            "warnings": warnings
        }))
    }

    async fn handle_dispatch_session(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let task_id = required_string("task_id", params)?;
        let actor = parse_action_actor(
            params.get("actor").and_then(Value::as_str),
            ActionActor::Human,
        )?;
        let target_id = opt_trimmed_str(params.get("target_id"));
        let prompt = opt_trimmed_str(params.get("prompt"));
        let label = opt_trimmed_str(params.get("label"));
        let (session, task, target) = self
            .dispatch_session(
                &task_id,
                target_id.as_deref(),
                prompt.as_deref(),
                label.as_deref(),
                actor,
            )
            .await?;
        Ok(json!({
            "session": session,
            "task": task,
            "target": target
        }))
    }

    fn handle_attach_wild_session(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let session_id = opt_trimmed_str(params.get("session_id"));
        let agent = match params.get("agent_type").and_then(Value::as_str) {
            Some(raw) => Some(parse_agent_type(Some(raw))?),
            None => None,
        };
        let ext_id = opt_trimmed_str(params.get("external_session_id"));
        let existing_task_id = opt_trimmed_str(params.get("task_id"));
        let new_title = opt_trimmed_str(params.get("title"));
        let new_pid = opt_trimmed_str(params.get("project_id"));
        let new_desc = params
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let new_prio = parse_priority(params.get("priority").and_then(Value::as_str))?
            .unwrap_or(TaskPriority::P2);
        let new_tags = get_str_vec(params.get("tags"));
        let label = opt_trimmed_str(params.get("label"));
        let target_id = opt_trimmed_str(params.get("target_id"));
        let ws = opt_trimmed_str(params.get("workspace_path"));
        let ssh = opt_trimmed_str(params.get("ssh_host"));
        let mode =
            parse_opt_environment_mode(params.get("environment_mode").and_then(Value::as_str))?;

        let attached = self.attach_wild_session(
            session_id.as_deref(),
            agent,
            ext_id.as_deref(),
            existing_task_id.as_deref(),
            new_title.as_deref(),
            new_pid.as_deref(),
            new_desc,
            new_prio,
            &new_tags,
            label.as_deref(),
            target_id.as_deref(),
            ws.as_deref(),
            ssh.as_deref(),
            mode,
        )?;
        Ok(json!({
            "session": attached.session,
            "task": attached.task,
            "created_task": attached.created_task,
            "fired_triggers": attached.fired_triggers
        }))
    }

    async fn handle_focus_session(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, HubServiceError> {
        let session_id = opt_trimmed_str(params.get("session_id"));
        let agent = match params.get("agent_type").and_then(Value::as_str) {
            Some(raw) => Some(parse_agent_type(Some(raw))?),
            None => None,
        };
        let ext_id = opt_trimmed_str(params.get("external_session_id"));
        let target_id = opt_trimmed_str(params.get("target_id"));

        let (focused, session) = self
            .focus_session(
                session_id.as_deref(),
                agent,
                ext_id.as_deref(),
                target_id.as_deref(),
            )
            .await?;
        Ok(json!({
            "focused": focused,
            "session_id": session.id,
            "external_session_id": session.external_session_id,
            "agent_type": session.agent_type.as_str()
        }))
    }

    // MARK: - Internal Helpers

    fn merged_wild_sessions(
        &self,
        all_db: Option<&[AgentSession]>,
    ) -> Result<Vec<AgentSession>, HubServiceError> {
        let owned;
        let sessions: &[AgentSession] = match all_db {
            Some(slice) => slice,
            None => {
                owned = self.store.list_sessions(None)?;
                &owned
            }
        };

        let bound_keys: HashSet<SessionLookupKey> = sessions
            .iter()
            .filter(|s| s.has_any_binding())
            .map(|s| SessionLookupKey::new(s.agent_type, &s.external_session_id))
            .collect();
        let all_db_unbound: Vec<&AgentSession> =
            sessions.iter().filter(|s| !s.has_any_binding()).collect();
        let db_unbound_keys: HashSet<SessionLookupKey> = all_db_unbound
            .iter()
            .map(|s| SessionLookupKey::new(s.agent_type, &s.external_session_id))
            .collect();
        let mut combined: Vec<AgentSession> = all_db_unbound
            .into_iter()
            .filter(|s| s.state != SessionState::Closed)
            .cloned()
            .collect();

        let cache = self.cached_wild_sessions.lock().unwrap();
        for wild in cache.values() {
            let key = wild.lookup_key();
            if wild.state != SessionState::Closed
                && !bound_keys.contains(&key)
                && !db_unbound_keys.contains(&key)
            {
                combined.push(wild.to_agent_session());
            }
        }
        combined.sort_by_key(|a| std::cmp::Reverse(a.last_active_at));
        Ok(combined)
    }

    fn build_snapshot(&self, include_archived: bool) -> Result<HubSnapshot, HubServiceError> {
        let projects = self.store.list_projects(true)?;
        let targets = self.store.list_targets(None)?;
        let all_tasks = self.store.list_tasks(None, false, None, true)?;
        let tasks: Vec<TodoTask> = if include_archived {
            all_tasks.clone()
        } else {
            all_tasks
                .iter()
                .filter(|t| t.status != TaskStatus::Archived)
                .cloned()
                .collect()
        };
        let all_sessions = self.store.list_sessions(None)?;
        let rules = self.store.list_rules(None, None)?;
        let wild_sessions = self.merged_wild_sessions(Some(&all_sessions))?;

        let active_tasks: Vec<&TodoTask> = tasks
            .iter()
            .filter(|t| t.status != TaskStatus::Archived)
            .collect();
        let active_non_terminal_ids: HashSet<&str> = all_tasks
            .iter()
            .filter(|t| !t.status.is_terminal())
            .map(|t| t.id.as_str())
            .collect();
        let archived_ids: HashSet<&str> = all_tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Archived)
            .map(|t| t.id.as_str())
            .collect();

        let counts = HubCounts {
            attention: active_tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Attention)
                .count(),
            running: all_sessions
                .iter()
                .filter(|s| {
                    if !s.task_bindings.is_empty() {
                        s.task_bindings.iter().any(|b| {
                            !b.ignored
                                && b.state_override.unwrap_or(s.state) == SessionState::Running
                                && active_non_terminal_ids.contains(b.task_id.as_str())
                        })
                    } else {
                        !s.ignored
                            && s.state == SessionState::Running
                            && s.task_id
                                .as_deref()
                                .is_some_and(|tid| active_non_terminal_ids.contains(tid))
                    }
                })
                .count(),
            blocked: active_tasks
                .iter()
                .filter(|t| t.status == TaskStatus::Blocked)
                .count(),
            in_review: active_tasks
                .iter()
                .filter(|t| t.status == TaskStatus::InReview)
                .count(),
            in_progress: active_tasks
                .iter()
                .filter(|t| t.status == TaskStatus::InProgress)
                .count(),
        };

        let visible_sessions = if include_archived {
            all_sessions
        } else {
            all_sessions
                .into_iter()
                .filter(|s| {
                    if !s.task_ids.is_empty() {
                        s.task_ids
                            .iter()
                            .any(|tid| !archived_ids.contains(tid.as_str()))
                    } else {
                        s.task_id
                            .as_deref()
                            .is_none_or(|tid| !archived_ids.contains(tid))
                    }
                })
                .collect()
        };

        Ok(HubSnapshot {
            counts,
            projects,
            targets,
            tasks,
            sessions: visible_sessions,
            wild_sessions,
            rules,
        })
    }

    fn schedule_handoff(
        &self,
        triggers: Vec<HandoffTrigger>,
        session: Option<AgentSession>,
        task: Option<TodoTask>,
        sibling_sessions: Option<Vec<AgentSession>>,
        event_id: Option<String>,
    ) {
        if triggers.is_empty()
            || session.as_ref().is_some_and(|s| s.ignored)
            || task.as_ref().is_some_and(|t| t.status.is_terminal())
        {
            return;
        }
        let mut session = session;
        if let Some(ref mut sess) = session {
            if sess.label.trim().is_empty() {
                let key = SessionLookupKey::new(sess.agent_type, &sess.external_session_id);
                if let Some(wild) = self.cached_wild_sessions.lock().unwrap().get(&key) {
                    let wt = wild.title.trim();
                    if !wt.is_empty()
                        && wt != "Antigravity Session"
                        && wt != sess.external_session_id
                        && !crate::handoff::text_sanitizer::is_raw_uuid(wt)
                    {
                        sess.label = wt.to_string();
                    }
                }
            }
        }
        let resolved_task = task.or_else(|| {
            session
                .as_ref()
                .and_then(|s| s.task_id.as_deref())
                .and_then(|tid| self.store.get_task(tid).ok().flatten())
        });
        let resolved_target = session
            .as_ref()
            .and_then(|s| s.target_id.as_deref())
            .and_then(|tid| self.store.get_target(tid).ok().flatten())
            .or_else(|| {
                let sess = session.as_ref()?;
                let ws = sess.workspace_path.as_deref()?.trim().trim_end_matches('/');
                if ws.is_empty() {
                    return None;
                }
                let ssh = sess
                    .ssh_host
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let targets = self.store.list_targets(None).ok()?;
                targets.into_iter().find(|t| {
                    let t_ws = t.workspace_path.trim().trim_end_matches('/');
                    let t_ssh = t
                        .ssh_host
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    t_ws == ws && t_ssh == ssh
                })
            });
        let resolved_project = resolved_task
            .as_ref()
            .and_then(|t| t.project_id.as_deref())
            .or_else(|| resolved_target.as_ref().map(|t| t.project_id.as_str()))
            .and_then(|pid| self.store.get_project(pid).ok().flatten());
        let resolved_siblings = sibling_sessions.unwrap_or_else(|| {
            resolved_task
                .as_ref()
                .and_then(|t| self.store.list_sessions(Some(&t.id)).ok())
                .map(|v| v.into_iter().filter(|s| !s.ignored).collect())
                .unwrap_or_default()
        });
        let applicable_rules = self
            .store
            .list_applicable_rules(
                resolved_project.as_ref().map(|p| p.id.as_str()),
                resolved_task.as_ref().map(|t| t.id.as_str()),
                session.as_ref().map(|s| s.id.as_str()),
                None,
            )
            .unwrap_or_default();

        let context = HandoffContext {
            project: resolved_project,
            task: resolved_task,
            session,
            sibling_sessions: resolved_siblings,
            environment: Default::default(),
        };

        let executor = Arc::clone(&self.handoff_executor);
        let pending = Arc::clone(&self.pending_handoffs);
        let handoff_id = new_uuid();
        let hid_for_cleanup = handoff_id.clone();

        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let handle = rt.spawn(async move {
                let _ = executor
                    .execute(
                        &triggers,
                        context,
                        resolved_target.as_ref(),
                        &applicable_rules,
                        event_id.as_deref(),
                    )
                    .await;
                pending.lock().unwrap().remove(&hid_for_cleanup);
            });
            self.pending_handoffs
                .lock()
                .unwrap()
                .insert(handoff_id, handle);
        }
    }
}

fn select_representative_session(
    active: &[AgentSession],
    triggers: &[HandoffTrigger],
) -> Option<AgentSession> {
    let max_by_time = |list: Vec<&AgentSession>| -> Option<AgentSession> {
        list.into_iter()
            .max_by_key(|s| (s.last_active_at, s.updated_at))
            .cloned()
    };

    if triggers.contains(&HandoffTrigger::OnAllSessionsDone) {
        let turn_done: Vec<&AgentSession> = active
            .iter()
            .filter(|s| s.state == SessionState::TurnDone)
            .collect();
        let with_urls: Vec<&AgentSession> = turn_done
            .iter()
            .copied()
            .filter(|s| !s.extracted_urls.is_empty())
            .collect();
        if let Some(best) = max_by_time(with_urls) {
            return Some(best);
        }
        if let Some(best) = max_by_time(turn_done) {
            return Some(best);
        }
        return max_by_time(active.iter().collect());
    }
    if triggers.contains(&HandoffTrigger::OnWaitingInput) {
        let waiting: Vec<&AgentSession> = active
            .iter()
            .filter(|s| s.state == SessionState::WaitingInput)
            .collect();
        if let Some(best) = max_by_time(waiting) {
            return Some(best);
        }
    }
    if triggers.contains(&HandoffTrigger::OnSessionFailed) {
        let failed: Vec<&AgentSession> = active
            .iter()
            .filter(|s| s.state == SessionState::Failed)
            .collect();
        if let Some(best) = max_by_time(failed) {
            return Some(best);
        }
    }
    max_by_time(active.iter().collect())
}

fn map_hook_event_name(raw: &str) -> Result<SessionState, HubServiceError> {
    let norm = raw.trim().to_ascii_lowercase();
    if norm == TaskStatus::Done.as_str() {
        return Err(StateMachineError::HumanOnlyDoneRequired.into());
    }
    match norm.as_str() {
        "sessionstart"
        | "session_start"
        | "userpromptsubmit"
        | "user_prompt_submit"
        | "preinvocation"
        | "pre_invocation"
        | "postinvocation"
        | "post_invocation"
        | "posttooluse"
        | "post_tool_use"
        | "running" => Ok(SessionState::Running),
        "permissionrequest" | "permission_request" | "notification" | "waiting_input" => {
            Ok(SessionState::WaitingInput)
        }
        "blocked" => Ok(SessionState::Blocked),
        "stop" | "turn_done" => Ok(SessionState::TurnDone),
        "sessionend" | "session_end" | "closed" => Ok(SessionState::Closed),
        "failed" => Ok(SessionState::Failed),
        "queued" => Ok(SessionState::Queued),
        _ => Err(HubServiceError::InvalidParameter(
            "event_name",
            format!("Unsupported hook event '{raw}'"),
        )),
    }
}

fn extract_invocation_num(params: &Map<String, Value>, payload_json: &str) -> Option<i64> {
    if let Some(n) = params
        .get("invocationNum")
        .or_else(|| params.get("invocation_num"))
        .and_then(Value::as_i64)
    {
        return Some(n);
    }
    if !payload_json.is_empty() {
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(payload_json) {
            if let Some(n) = obj
                .get("invocationNum")
                .or_else(|| obj.get("invocation_num"))
                .and_then(Value::as_i64)
            {
                return Some(n);
            }
        }
    }
    None
}

fn hook_event_preserves_blocked(
    raw: &str,
    params: &Map<String, Value>,
    payload_json: &str,
) -> bool {
    let norm = raw.trim().to_ascii_lowercase();
    if matches!(
        norm.as_str(),
        "stop"
            | "turn_done"
            | "posttooluse"
            | "post_tool_use"
            | "postinvocation"
            | "post_invocation"
    ) {
        return true;
    }
    // In Antigravity, `PreInvocation` fires before EVERY LLM step in the turn:
    // - `invocationNum == 0` is a fresh user turn (clears previous blocked state).
    // - `invocationNum > 0` is a mid-turn continuation right after tool calls
    //   (e.g. immediately after `tether_report_status(state="blocked")`), so it
    //   MUST preserve `blocked` and per-task overrides instead of wiping them.
    if matches!(norm.as_str(), "preinvocation" | "pre_invocation") {
        if let Some(inv_num) = extract_invocation_num(params, payload_json) {
            return inv_num > 0;
        }
    }
    false
}

fn required_string(key: &'static str, params: &Map<String, Value>) -> Result<String, HubServiceError> {
    opt_trimmed_str(params.get(key)).ok_or(HubServiceError::MissingParameter(key))
}

fn opt_trimmed_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn get_str_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_agent_type(raw: Option<&str>) -> Result<AgentType, HubServiceError> {
    let s = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(HubServiceError::MissingParameter("agent_type"))?;
    AgentType::parse(s).ok_or_else(|| {
        HubServiceError::InvalidParameter(
            "agent_type",
            "Must be 'codex' or 'antigravity'".to_string(),
        )
    })
}

fn parse_environment_mode(raw: Option<&str>) -> Result<EnvironmentMode, HubServiceError> {
    let s = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(HubServiceError::MissingParameter("environment_mode"))?;
    EnvironmentMode::parse(s).ok_or_else(|| {
        HubServiceError::InvalidParameter(
            "environment_mode",
            "Must be 'local' or 'client_ssh'".to_string(),
        )
    })
}

fn parse_opt_environment_mode(
    raw: Option<&str>,
) -> Result<Option<EnvironmentMode>, HubServiceError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    EnvironmentMode::parse(s).map(Some).ok_or_else(|| {
        HubServiceError::InvalidParameter(
            "environment_mode",
            "Must be 'local' or 'client_ssh'".to_string(),
        )
    })
}

fn parse_action_actor(
    raw: Option<&str>,
    default_actor: ActionActor,
) -> Result<ActionActor, HubServiceError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_actor);
    };
    ActionActor::parse(s).ok_or_else(|| {
        HubServiceError::InvalidParameter(
            "actor",
            "Must be 'human', 'agent', or 'system'".to_string(),
        )
    })
}

fn parse_priority(raw: Option<&str>) -> Result<Option<TaskPriority>, HubServiceError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    TaskPriority::parse(s).map(Some).ok_or_else(|| {
        HubServiceError::InvalidParameter("priority", "Must be p0, p1, p2, or p3".to_string())
    })
}

fn parse_milestones_mode(raw: Option<&str>) -> Result<bool, HubServiceError> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    match s.to_ascii_lowercase().as_str() {
        "replace" => Ok(false),
        "append" => Ok(true),
        _ => Err(HubServiceError::InvalidParameter(
            "mode",
            "Must be 'replace' or 'append'".to_string(),
        )),
    }
}

fn parse_opt_date(val: Option<&Value>) -> Result<Option<Timestamp>, HubServiceError> {
    let Some(v) = val else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(dt) = TetherTime::parse_iso8601(s) {
            return Ok(Some(dt));
        }
        if let Ok(num) = s.parse::<f64>() {
            let ms = if num > 10_000_000_000.0 {
                num as i64
            } else {
                (num * 1000.0).round() as i64
            };
            return Ok(Some(TetherTime::from_millis(ms)));
        }
        return Err(HubServiceError::InvalidParameter(
            "timestamp",
            format!("Invalid ISO-8601 date: {s}"),
        ));
    }
    if let Some(num) = v.as_f64() {
        let ms = if num > 10_000_000_000.0 {
            num as i64
        } else {
            (num * 1000.0).round() as i64
        };
        return Ok(Some(TetherTime::from_millis(ms)));
    }
    Ok(None)
}
