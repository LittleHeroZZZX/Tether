use crate::config::{AppAppearance, AppLanguage, PreferencesStore, ShortcutConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
use tauri_plugin_updater::UpdaterExt;
#[cfg(target_os = "macos")]
use tether_core::adapters::macos_request_accessibility_prompt;
use tether_core::adapters::{
    macos_accessibility_trusted, AdapterDiscoveryWarning, AntigravityHooksInstallResult,
    AntigravityHooksStatus, CodexHooksInstallResult, CodexHooksStatus, DiscoveredTarget,
    RemindersProjectMapping, RemindersStateSnapshot, RemindersSyncService, RemindersTaskLink,
    RemoteHostIntegrationStatus, SshTunnelState,
};
use tether_core::domain::*;
use tether_core::handoff::{
    macos_notifications_auth_status, macos_notifications_deliver,
    macos_notifications_request_auth, NotificationPayload, UrlExtractor, UrlOpener,
};
use tether_core::ipc::{HubCounts, HubService, IpcServer};
use tether_core::state_machine::ActionActor;

pub fn current_platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

pub const TRAY_ID: &str = "tether-tray";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum WebSidebarDestination {
    #[serde(rename = "all")]
    All,
    #[serde(rename = "attention")]
    Attention,
    #[serde(rename = "inProgress")]
    InProgress,
    #[serde(rename = "blocked")]
    Blocked,
    #[serde(rename = "inReview")]
    InReview,
    #[serde(rename = "backlog")]
    Backlog,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "archived")]
    Archived,
    #[serde(rename = "inbox")]
    Inbox,
    #[serde(rename = "project")]
    Project {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    #[serde(rename = "wildSessions")]
    WildSessions,
    #[serde(rename = "settings")]
    Settings,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebCodexHooksStatusDTO {
    pub installed: bool,
    pub hooks_path: String,
    pub configured_events: Vec<String>,
    pub missing_events: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_config_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_installed: Option<bool>,
    pub error_message: Option<String>,
}

impl From<&CodexHooksStatus> for WebCodexHooksStatusDTO {
    fn from(s: &CodexHooksStatus) -> Self {
        Self {
            installed: s.is_fully_installed,
            hooks_path: s.hooks_path.clone(),
            configured_events: s.installed_events.clone(),
            missing_events: s.missing_events.clone(),
            mcp_config_path: None,
            mcp_installed: None,
            error_message: s.error_message.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WebCodexHooksInstallResultDTO {
    pub hooks_path: String,
    pub backup_path: Option<String>,
    pub installed_events: Vec<String>,
}

impl From<&CodexHooksInstallResult> for WebCodexHooksInstallResultDTO {
    fn from(r: &CodexHooksInstallResult) -> Self {
        Self {
            hooks_path: r.hooks_path.clone(),
            backup_path: r.backup_path.clone(),
            installed_events: r.events_updated.clone(),
        }
    }
}

impl From<&AntigravityHooksStatus> for WebCodexHooksStatusDTO {
    fn from(s: &AntigravityHooksStatus) -> Self {
        Self {
            installed: s.is_fully_installed,
            hooks_path: s.hooks_path.clone(),
            configured_events: s.installed_events.clone(),
            missing_events: s.missing_events.clone(),
            mcp_config_path: (!s.mcp_config_path.is_empty()).then(|| s.mcp_config_path.clone()),
            mcp_installed: Some(s.mcp_installed),
            error_message: s.error_message.clone(),
        }
    }
}

impl From<&AntigravityHooksInstallResult> for WebCodexHooksInstallResultDTO {
    fn from(r: &AntigravityHooksInstallResult) -> Self {
        Self {
            hooks_path: r.hooks_path.clone(),
            backup_path: r.backup_path.clone(),
            installed_events: r.events_updated.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAdapterWarningDTO {
    pub agent_type: String,
    pub message: String,
}

impl From<&AdapterDiscoveryWarning> for WebAdapterWarningDTO {
    fn from(w: &AdapterDiscoveryWarning) -> Self {
        Self {
            agent_type: w.agent_type.as_str().to_string(),
            message: w.message.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WebAppStateDTO {
    pub counts: HubCounts,
    pub projects: Vec<Project>,
    pub targets: Vec<WorkspaceTarget>,
    pub tasks: Vec<TodoTask>,
    pub sessions: Vec<AgentSession>,
    pub wild_sessions: Vec<AgentSession>,
    pub rules: Vec<HandoffRule>,
    pub language: String,
    pub appearance: String,
    pub effective_theme: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_destination: Option<WebSidebarDestination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_task_id: Option<Option<String>>,
    pub codex_hooks_status: Option<WebCodexHooksStatusDTO>,
    pub last_hooks_install_result: Option<WebCodexHooksInstallResultDTO>,
    pub antigravity_hooks_status: Option<WebCodexHooksStatusDTO>,
    pub last_antigravity_hooks_install_result: Option<WebCodexHooksInstallResultDTO>,
    pub last_import_summary: Option<String>,
    pub last_import_warnings: Vec<WebAdapterWarningDTO>,
    pub ipc_warning_message: Option<String>,
    pub error_message: Option<String>,
    pub is_refreshing_wild_sessions: bool,
    pub is_importing_targets: bool,
    pub onboarding_completed: bool,
    pub accessibility_trusted: bool,
    pub reminders: RemindersStateSnapshot,
    pub remote_hosts: Vec<RemoteHostIntegrationStatus>,
    pub is_inspecting_remote_hosts: bool,
    pub installing_remote_host: Option<String>,
    pub notification_auth_status: String,
    pub ai_notification_summary: bool,
    pub shortcuts: ShortcutConfig,
    pub app_version: String,
    pub platform: String,
}

pub struct UiMutableState {
    pub language: AppLanguage,
    pub appearance: AppAppearance,
    pub shortcuts: ShortcutConfig,
    pub selected_destination: WebSidebarDestination,
    pub selected_task_id: Option<String>,
    pub codex_hooks_status: Option<CodexHooksStatus>,
    pub last_hooks_install_result: Option<CodexHooksInstallResult>,
    pub antigravity_hooks_status: Option<AntigravityHooksStatus>,
    pub last_antigravity_hooks_install_result: Option<AntigravityHooksInstallResult>,
    pub last_import_summary: Option<String>,
    pub last_import_warnings: Vec<AdapterDiscoveryWarning>,
    pub ipc_warning_message: Option<String>,
    pub error_message: Option<String>,
    pub is_refreshing_wild_sessions: bool,
    pub is_importing_targets: bool,
    pub is_syncing_reminders: bool,
    pub onboarding_completed: bool,
    pub remote_hosts: Vec<RemoteHostIntegrationStatus>,
    pub is_inspecting_remote_hosts: bool,
    pub installing_remote_host: Option<String>,
    pub notification_auth_status: String,
}

pub struct AppRuntimeState {
    pub hub_service: Arc<HubService>,
    pub reminders_sync: Arc<RemindersSyncService>,
    pub url_opener: Arc<dyn UrlOpener>,
    pub ipc_server: Mutex<Option<IpcServer>>,
    pub prefs: PreferencesStore,
    pub suppress_activation: bool,
    pub ui: Mutex<UiMutableState>,
}

impl AppRuntimeState {
    pub fn build_state_dto(&self, include_navigation: bool) -> WebAppStateDTO {
        let snapshot = self.hub_service.current_snapshot(true);
        let mut ui = self.ui.lock().unwrap();

        let snap = match snapshot {
            Ok(s) => s,
            Err(e) => {
                ui.error_message = Some(e.to_string());
                tether_core::ipc::HubSnapshot {
                    counts: HubCounts::default(),
                    projects: Vec::new(),
                    targets: Vec::new(),
                    tasks: Vec::new(),
                    sessions: Vec::new(),
                    wild_sessions: Vec::new(),
                    rules: Vec::new(),
                }
            }
        };

        if let Some(ref sel) = ui.selected_task_id {
            if !snap.tasks.iter().any(|t| &t.id == sel) {
                ui.selected_task_id = None;
            }
        }

        let is_syncing_reminders = ui.is_syncing_reminders;
        let language = ui.language.as_str().to_string();
        let appearance = ui.appearance.as_str().to_string();
        let effective_theme = ui.appearance.effective_theme().to_string();
        let shortcuts = ui.shortcuts.clone();
        let selected_destination = include_navigation.then(|| ui.selected_destination.clone());
        let selected_task_id = include_navigation.then(|| ui.selected_task_id.clone());
        let codex_hooks_status = ui.codex_hooks_status.as_ref().map(Into::into);
        let last_hooks_install_result = ui.last_hooks_install_result.as_ref().map(Into::into);
        let antigravity_hooks_status = ui.antigravity_hooks_status.as_ref().map(Into::into);
        let last_antigravity_hooks_install_result = ui
            .last_antigravity_hooks_install_result
            .as_ref()
            .map(Into::into);
        let last_import_summary = ui.last_import_summary.clone();
        let last_import_warnings = ui.last_import_warnings.iter().map(Into::into).collect();
        let ipc_warning_message = ui.ipc_warning_message.clone();
        let error_message = ui.error_message.clone();
        let is_refreshing_wild_sessions = ui.is_refreshing_wild_sessions;
        let is_importing_targets = ui.is_importing_targets;
        let onboarding_completed = ui.onboarding_completed;
        let mut remote_hosts = ui.remote_hosts.clone();
        let is_inspecting_remote_hosts = ui.is_inspecting_remote_hosts;
        let installing_remote_host = ui.installing_remote_host.clone();
        let notification_auth_status = ui.notification_auth_status.clone();
        drop(ui);

        // Overlay live tunnel states onto cached remote_hosts & include any newly known SSH hosts
        let known_hosts = self.hub_service.discover_known_ssh_hosts();
        let tunnel_mgr = self.hub_service.tunnel_manager();
        for host in known_hosts {
            if !remote_hosts.iter().any(|r| r.host == host) {
                let tinfo = tunnel_mgr.as_ref().and_then(|m| m.get_tunnel_info(&host));
                remote_hosts.push(RemoteHostIntegrationStatus {
                    host,
                    reachable: false,
                    remote_home: None,
                    bridge_installed: false,
                    bridge_version: None,
                    bridge_up_to_date: false,
                    antigravity_hooks_installed: false,
                    antigravity_hooks_missing: vec![
                        "SessionStart".to_string(),
                        "PreInvocation".to_string(),
                        "Stop".to_string(),
                    ],
                    antigravity_mcp_installed: false,
                    codex_present: false,
                    codex_hooks_installed: false,
                    remote_socket_present: false,
                    tunnel_state: tinfo
                        .as_ref()
                        .map(|t| t.state)
                        .unwrap_or(SshTunnelState::Disconnected),
                    tunnel_reconnect_attempts: tinfo
                        .as_ref()
                        .map(|t| t.reconnect_attempts)
                        .unwrap_or(0),
                    tunnel_last_error: tinfo.and_then(|t| t.last_error),
                    error_message: None,
                });
            }
        }
        if let Some(ref mgr) = tunnel_mgr {
            for rh in &mut remote_hosts {
                if let Some(tinfo) = mgr.get_tunnel_info(&rh.host) {
                    rh.tunnel_state = tinfo.state;
                    rh.tunnel_reconnect_attempts = tinfo.reconnect_attempts;
                    rh.tunnel_last_error = tinfo.last_error;
                }
            }
        }

        let accessibility_trusted = macos_accessibility_trusted();
        let ai_notification_summary = self.hub_service.store.is_ai_notification_summary_enabled();
        let reminders = self
            .reminders_sync
            .snapshot(&self.hub_service.store, is_syncing_reminders);

        WebAppStateDTO {
            counts: snap.counts,
            projects: snap.projects,
            targets: snap.targets,
            tasks: snap.tasks,
            sessions: snap.sessions,
            wild_sessions: snap.wild_sessions,
            rules: snap.rules,
            language,
            appearance,
            effective_theme,
            selected_destination,
            selected_task_id,
            codex_hooks_status,
            last_hooks_install_result,
            antigravity_hooks_status,
            last_antigravity_hooks_install_result,
            last_import_summary,
            last_import_warnings,
            ipc_warning_message,
            error_message,
            is_refreshing_wild_sessions,
            is_importing_targets,
            onboarding_completed,
            accessibility_trusted,
            reminders,
            remote_hosts,
            is_inspecting_remote_hosts,
            installing_remote_host,
            notification_auth_status,
            ai_notification_summary,
            shortcuts,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            platform: current_platform_name().to_string(),
        }
    }

    pub fn trigger_reminders_sync_if_mapped(
        self: &Arc<Self>,
        app: &AppHandle,
        project_id: Option<&str>,
    ) {
        let Some(pid) = project_id else {
            return;
        };
        let is_mapped = self
            .hub_service
            .store
            .list_reminders_mappings()
            .ok()
            .is_some_and(|ms| ms.iter().any(|m| m.enabled && m.project_id == pid));
        if !is_mapped {
            return;
        }
        let rt = Arc::clone(self);
        let app_clone = app.clone();
        let pid_owned = pid.to_string();
        tauri::async_runtime::spawn(async move {
            let sync_svc = Arc::clone(&rt.reminders_sync);
            let hub = Arc::clone(&rt.hub_service);
            let res = tokio::task::spawn_blocking(move || sync_svc.sync_project(&hub, &pid_owned))
                .await;
            if let Ok(r) = res {
                if r.has_changes() || !r.errors.is_empty() {
                    let _ = rt.emit_state(&app_clone, false);
                }
            }
        });
    }

    pub fn sync_reminders_after_project_move(
        self: &Arc<Self>,
        app: &AppHandle,
        old_links: Vec<RemindersTaskLink>,
        new_project_id: Option<String>,
    ) {
        let new_mapped = new_project_id.as_deref().is_some_and(|pid| {
            self.hub_service
                .store
                .list_reminders_mappings()
                .ok()
                .is_some_and(|ms| ms.iter().any(|m| m.enabled && m.project_id == pid))
        });
        if old_links.is_empty() && !new_mapped {
            return;
        }
        let rt = Arc::clone(self);
        let app_clone = app.clone();
        tauri::async_runtime::spawn(async move {
            let sync_svc = Arc::clone(&rt.reminders_sync);
            let hub = Arc::clone(&rt.hub_service);
            let new_pid_for_sync = if new_mapped { new_project_id } else { None };
            let res = tokio::task::spawn_blocking(move || {
                let mut changed = false;
                for link in old_links {
                    if sync_svc.delete_reminder_by_id(&link.reminder_id, &link.reminder_list_id) {
                        let _ = hub.store.delete_reminders_task_link(&link.task_id);
                        changed = true;
                    }
                }
                if let Some(pid) = new_pid_for_sync {
                    let sync_res = sync_svc.sync_project(&hub, &pid);
                    if sync_res.has_changes() || !sync_res.errors.is_empty() {
                        changed = true;
                    }
                }
                changed
            })
            .await;
            if matches!(res, Ok(true)) {
                let _ = rt.emit_state(&app_clone, false);
            }
        });
    }

    pub fn update_tray_title(&self, app: &AppHandle, counts: &HubCounts) {
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let summary = format!(
                "🔔 {} · ⚡ {} · ✅ {}",
                counts.attention, counts.running, counts.in_review
            );
            #[cfg(target_os = "macos")]
            {
                let _ = tray.set_title(Some(&summary));
            }
            let _ = tray.set_tooltip(Some(format!("Tether — {summary}")));
        }
    }

    pub fn emit_state(&self, app: &AppHandle, include_navigation: bool) -> WebAppStateDTO {
        let dto = self.build_state_dto(include_navigation);
        self.update_tray_title(app, &dto.counts);
        let _ = app.emit(
            "tether-event",
            json!({
                "type": "state",
                "payload": dto
            }),
        );
        dto
    }

    pub fn shutdown(&self) {
        self.hub_service.stop_wild_session_polling();
        self.hub_service.stop_tunnels();
        if let Some(server) = self.ipc_server.lock().unwrap().take() {
            server.stop();
        }
    }
}

pub fn validate_shortcut_config(shortcuts: &ShortcutConfig) -> Result<(Option<Shortcut>, Option<Shortcut>), String> {
    let parse_opt = |raw: &str| -> Result<Option<Shortcut>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        trimmed
            .parse::<Shortcut>()
            .map(Some)
            .map_err(|e| format!("Invalid shortcut '{trimmed}': {e}"))
    };

    let quick_add = parse_opt(&shortcuts.quick_add)?;
    let show_app = parse_opt(&shortcuts.show_app)?;
    let new_task = parse_opt(&shortcuts.new_task)?;
    let search = parse_opt(&shortcuts.search)?;

    if let (Some(a), Some(b)) = (quick_add, show_app) {
        if a.id() == b.id() {
            return Err("Global Quick Add and Switch to Tether cannot use the same shortcut".to_string());
        }
    }
    if let (Some(a), Some(b)) = (new_task, search) {
        if a.id() == b.id() {
            return Err("New Task and Focus Search cannot use the same shortcut".to_string());
        }
    }
    Ok((quick_add, show_app))
}

pub fn apply_global_shortcuts(
    app: &AppHandle,
    shortcuts: &ShortcutConfig,
    suppress_activation: bool,
) -> Result<(), String> {
    let (quick_add, show_app) = validate_shortcut_config(shortcuts)?;
    if suppress_activation {
        return Ok(());
    }

    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    if let Some(sc) = quick_add {
        gs.register(sc).map_err(|e| {
            format!(
                "Failed to register global shortcut '{}': {e}",
                shortcuts.quick_add
            )
        })?;
    }
    if let Some(sc) = show_app {
        gs.register(sc).map_err(|e| {
            format!(
                "Failed to register global shortcut '{}': {e}",
                shortcuts.show_app
            )
        })?;
    }
    Ok(())
}

pub fn show_main_window(app: &AppHandle, suppress_activation: bool) {
    #[cfg(target_os = "macos")]
    if !suppress_activation {
        let _ = app.show();
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        if !suppress_activation {
            let _ = win.set_focus();
        }
    }
}

pub fn hide_popover_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("popover") {
        let _ = win.hide();
    }
}

pub fn show_quickadd_window(app: &AppHandle, suppress_activation: bool) {
    if let Some(win) = app.get_webview_window("quickadd") {
        let _ = win.center();
        let _ = win.show();
        if !suppress_activation {
            let _ = win.set_focus();
        }
    }
}

pub fn toggle_quickadd_window(app: &AppHandle, suppress_activation: bool) {
    if let Some(win) = app.get_webview_window("quickadd") {
        if win.is_visible().unwrap_or(false) {
            let _ = win.hide();
        } else {
            show_quickadd_window(app, suppress_activation);
        }
    }
}

pub fn hide_quickadd_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("quickadd") {
        let _ = win.hide();
    }
}

#[tauri::command]
pub async fn tether_rpc(
    window: WebviewWindow,
    app: AppHandle,
    state: tauri::State<'_, Arc<AppRuntimeState>>,
    method: String,
    params: Option<Map<String, Value>>,
) -> Result<Value, String> {
    let params = params.unwrap_or_default();
    let rt = Arc::clone(state.inner());

    let value = match method.as_str() {
        "getState" => serde_json::to_value(rt.build_state_dto(true)).unwrap_or(json!({})),

        "reload" => serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({})),

        "setLanguage" => {
            if let Some(lang) = AppLanguage::parse(params.get("language").and_then(Value::as_str)) {
                rt.ui.lock().unwrap().language = lang;
                rt.prefs.write_string(PreferencesStore::KEY_LANGUAGE, lang.as_str());
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "setAppearance" => {
            if let Some(appr) =
                AppAppearance::parse(params.get("appearance").and_then(Value::as_str))
            {
                rt.ui.lock().unwrap().appearance = appr;
                rt.prefs
                    .write_string(PreferencesStore::KEY_APPEARANCE, appr.as_str());
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "setShortcuts" => {
            let parsed = params
                .get("shortcuts")
                .cloned()
                .and_then(|v| serde_json::from_value::<ShortcutConfig>(v).ok());
            match parsed {
                Some(raw_next) => {
                    let next = raw_next.normalized();
                    let prev = rt.ui.lock().unwrap().shortcuts.clone();
                    match apply_global_shortcuts(&app, &next, rt.suppress_activation) {
                        Ok(()) => {
                            rt.ui.lock().unwrap().shortcuts = next.clone();
                            rt.prefs.write_shortcuts(&next);
                            let st = rt.emit_state(&app, false);
                            json!({ "ok": true, "error": null, "state": st })
                        }
                        Err(err) => {
                            // Roll back OS global shortcuts to previous valid configuration
                            let _ = apply_global_shortcuts(&app, &prev, rt.suppress_activation);
                            let st = rt.build_state_dto(false);
                            json!({ "ok": false, "error": err, "state": st })
                        }
                    }
                }
                None => {
                    let st = rt.build_state_dto(false);
                    json!({ "ok": false, "error": "Invalid shortcuts payload", "state": st })
                }
            }
        }

        "resetShortcuts" => {
            let defaults = ShortcutConfig::platform_default();
            let prev = rt.ui.lock().unwrap().shortcuts.clone();
            match apply_global_shortcuts(&app, &defaults, rt.suppress_activation) {
                Ok(()) => {
                    rt.ui.lock().unwrap().shortcuts = defaults.clone();
                    rt.prefs.write_shortcuts(&defaults);
                    let st = rt.emit_state(&app, false);
                    json!({ "ok": true, "error": null, "state": st })
                }
                Err(err) => {
                    let _ = apply_global_shortcuts(&app, &prev, rt.suppress_activation);
                    let st = rt.build_state_dto(false);
                    json!({ "ok": false, "error": err, "state": st })
                }
            }
        }

        "clearError" => {
            rt.ui.lock().unwrap().error_message = None;
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        // Window & Surface Controls
        "startWindowDrag" => {
            let _ = window.start_dragging();
            json!({})
        }

        "openMainWindow" => {
            hide_popover_window(&app);
            show_main_window(&app, rt.suppress_activation);
            json!({})
        }

        "selectTaskAndShow" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                {
                    let mut ui = rt.ui.lock().unwrap();
                    ui.selected_destination = WebSidebarDestination::All;
                    ui.selected_task_id = Some(tid.to_string());
                }
                hide_popover_window(&app);
                show_main_window(&app, rt.suppress_activation);
                let _ = app.emit(
                    "tether-event",
                    json!({
                        "type": "navigate",
                        "payload": {
                            "destination": { "kind": "all" },
                            "taskId": tid
                        }
                    }),
                );
            }
            json!({})
        }

        "openQuickAdd" => {
            hide_popover_window(&app);
            show_quickadd_window(&app, rt.suppress_activation);
            json!({})
        }

        "closeQuickAdd" => {
            hide_quickadd_window(&app);
            json!({})
        }

        "quitApp" => {
            rt.shutdown();
            app.exit(0);
            json!({})
        }

        // Projects
        "createProject" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let color = params
                .get("colorOrIcon")
                .and_then(Value::as_str)
                .unwrap_or("#6366f1")
                .to_string();
            let default_target = params
                .get("defaultTargetId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let pinned = params
                .get("pinned")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match rt.hub_service.create_project(
                None,
                name,
                color,
                default_target,
                pinned,
                PostActions::default(),
            ) {
                Ok(_) => rt.ui.lock().unwrap().error_message = None,
                Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "updateProject" => {
            if let Some(pv) = params.get("project") {
                if let Ok(proj) = serde_json::from_value::<Project>(pv.clone()) {
                    match rt.hub_service.update_project(proj) {
                        Ok(_) => rt.ui.lock().unwrap().error_message = None,
                        Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "toggleProjectPin" => {
            if let Some(pid) = params.get("projectId").and_then(Value::as_str) {
                if let Ok(Some(mut proj)) = rt.hub_service.store.get_project(pid) {
                    proj.pinned = !proj.pinned;
                    match rt.hub_service.update_project(proj) {
                        Ok(_) => rt.ui.lock().unwrap().error_message = None,
                        Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "deleteProject" => {
            if let Some(pid) = params.get("projectId").and_then(Value::as_str) {
                match rt.hub_service.delete_project(pid) {
                    Ok(_) => {
                        let mut ui = rt.ui.lock().unwrap();
                        ui.error_message = None;
                        if matches!(ui.selected_destination, WebSidebarDestination::Project { ref project_id } if project_id == pid) {
                            ui.selected_destination = WebSidebarDestination::All;
                        }
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        // Targets
        "upsertTarget" => {
            if let Some(tv) = params.get("target").and_then(Value::as_object) {
                let project_id = tv.get("project_id").and_then(Value::as_str);
                let label = tv.get("label").and_then(Value::as_str);
                let agent = tv
                    .get("agent_type")
                    .and_then(Value::as_str)
                    .and_then(AgentType::parse);
                let mode = tv
                    .get("environment_mode")
                    .and_then(Value::as_str)
                    .and_then(EnvironmentMode::parse);
                if let (Some(pid), Some(lbl), Some(ag), Some(md)) = (project_id, label, agent, mode) {
                    let mut target = WorkspaceTarget::new(pid, lbl, ag, md);
                    if let Some(id) = tv.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        target.id = id.to_string();
                    }
                    target.ssh_host = tv.get("ssh_host").and_then(Value::as_str).map(str::to_string);
                    target.workspace_path = tv
                        .get("workspace_path")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    match rt.hub_service.upsert_target(target) {
                        Ok(_) => rt.ui.lock().unwrap().error_message = None,
                        Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "deleteTarget" => {
            if let Some(tid) = params.get("targetId").and_then(Value::as_str) {
                match rt.hub_service.delete_target(tid) {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "setDefaultTarget" => {
            if let (Some(pid), Some(tid)) = (
                params.get("projectId").and_then(Value::as_str),
                params.get("targetId").and_then(Value::as_str),
            ) {
                if let Ok(Some(mut proj)) = rt.hub_service.store.get_project(pid) {
                    proj.default_target_id = Some(tid.to_string());
                    match rt.hub_service.update_project(proj) {
                        Ok(_) => rt.ui.lock().unwrap().error_message = None,
                        Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "importTargets" => {
            rt.ui.lock().unwrap().is_importing_targets = true;
            let _ = rt.emit_state(&app, false);
            let agent = params
                .get("agentType")
                .and_then(Value::as_str)
                .and_then(AgentType::parse);
            match rt.hub_service.import_targets(agent, None, true, None).await {
                Ok((res, warnings)) => {
                    let mut ui = rt.ui.lock().unwrap();
                    ui.last_import_warnings = warnings;
                    ui.last_import_summary = Some(match ui.language {
                        AppLanguage::ZhHans => format!(
                            "已导入 {} 个项目、{} 个目标",
                            res.created_project_count, res.created_target_count
                        ),
                        AppLanguage::En => format!(
                            "Imported {} project(s), {} target(s)",
                            res.created_project_count, res.created_target_count
                        ),
                    });
                    ui.error_message = None;
                }
                Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
            }
            rt.ui.lock().unwrap().is_importing_targets = false;
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        // Tasks
        "createTask" => {
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let description = params
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let project_id = params
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let parent_task_id = params
                .get("parentTaskId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let priority = params
                .get("priority")
                .and_then(Value::as_str)
                .and_then(TaskPriority::parse)
                .unwrap_or(TaskPriority::P2);
            let post_actions: PostActions = params
                .get("postActions")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();

            let created = match rt.hub_service.create_task(
                None,
                project_id.clone(),
                title,
                description,
                priority,
                Vec::new(),
                None,
                Vec::new(),
                post_actions,
            ) {
                Ok(mut task) => {
                    if let Some(ref pid) = parent_task_id {
                        match rt.hub_service.set_task_parent(&task.id, Some(pid)) {
                            Ok(updated) => task = updated,
                            Err(e) => {
                                rt.ui.lock().unwrap().error_message = Some(e.to_string());
                            }
                        }
                    }
                    let mut ui = rt.ui.lock().unwrap();
                    if parent_task_id.is_none() {
                        ui.selected_task_id = Some(task.id.clone());
                    }
                    ui.error_message = None;
                    drop(ui);
                    rt.trigger_reminders_sync_if_mapped(&app, task.project_id.as_deref());
                    Some(task)
                }
                Err(e) => {
                    rt.ui.lock().unwrap().error_message = Some(e.to_string());
                    None
                }
            };
            let st = rt.emit_state(&app, false);
            json!({ "task": created, "state": st })
        }

        "setTaskParent" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                let parent_id = params
                    .get("parentTaskId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let prev_project_id = rt
                    .hub_service
                    .store
                    .get_task(tid)
                    .ok()
                    .flatten()
                    .and_then(|t| t.project_id);
                let mut moved_ids = vec![tid.to_string()];
                if let Ok(desc) = rt.hub_service.store.list_descendant_task_ids(tid) {
                    moved_ids.extend(desc);
                }
                let old_links: Vec<RemindersTaskLink> = moved_ids
                    .iter()
                    .filter_map(|id| {
                        rt.hub_service
                            .store
                            .get_reminders_task_link_by_task(id)
                            .ok()
                            .flatten()
                    })
                    .collect();
                match rt.hub_service.set_task_parent(tid, parent_id) {
                    Ok(updated) => {
                        rt.ui.lock().unwrap().error_message = None;
                        if updated.project_id != prev_project_id {
                            rt.sync_reminders_after_project_move(
                                &app,
                                old_links,
                                updated.project_id.clone(),
                            );
                        } else {
                            rt.trigger_reminders_sync_if_mapped(&app, updated.project_id.as_deref());
                        }
                    }
                    Err(e) => {
                        rt.ui.lock().unwrap().error_message = Some(e.to_string());
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "createQuickAddTask" => {
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let project_id = params
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let priority = params
                .get("priority")
                .and_then(Value::as_str)
                .and_then(TaskPriority::parse)
                .unwrap_or(TaskPriority::P2);
            let follow_up_url = params
                .get("followUpURL")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let target_id = params
                .get("targetId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let dispatch_now = params
                .get("dispatchNow")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            let mut urls = Vec::new();
            let mut url_valid = true;
            if let Some(raw) = follow_up_url {
                if let Some(valid) = UrlExtractor::validate_explicit_url(raw) {
                    urls.push(valid);
                } else {
                    rt.ui.lock().unwrap().error_message =
                        Some(format!("Invalid http/https URL: {raw}"));
                    url_valid = false;
                }
            }

            let mut created_task = None;
            if url_valid {
                match rt.hub_service.create_task(
                    None,
                    project_id.clone(),
                    title,
                    String::new(),
                    priority,
                    Vec::new(),
                    None,
                    Vec::new(),
                    PostActions::new(urls, false),
                ) {
                    Ok(task) => {
                        {
                            let mut ui = rt.ui.lock().unwrap();
                            ui.selected_task_id = Some(task.id.clone());
                            ui.selected_destination = match task.project_id.clone() {
                                Some(pid) => WebSidebarDestination::Project { project_id: pid },
                                None => WebSidebarDestination::Inbox,
                            };
                            ui.error_message = None;
                        }
                        if dispatch_now {
                            let resolved_tid = target_id.or_else(|| {
                                project_id.as_deref().and_then(|pid| {
                                    rt.hub_service
                                        .store
                                        .get_project(pid)
                                        .ok()
                                        .flatten()
                                        .and_then(|p| p.default_target_id)
                                        .or_else(|| {
                                            rt.hub_service
                                                .store
                                                .list_targets(Some(pid))
                                                .ok()
                                                .and_then(|v| v.into_iter().next().map(|t| t.id))
                                        })
                                })
                            });
                            if let Some(tid) = resolved_tid {
                                if let Err(e) = rt
                                    .hub_service
                                    .dispatch_session(
                                        &task.id,
                                        Some(&tid),
                                        None,
                                        None,
                                        ActionActor::Human,
                                    )
                                    .await
                                {
                                    rt.ui.lock().unwrap().error_message = Some(e.to_string());
                                }
                            }
                        }
                        created_task = rt
                            .hub_service
                            .store
                            .get_task(&task.id)
                            .ok()
                            .flatten()
                            .or(Some(task));
                        rt.trigger_reminders_sync_if_mapped(&app, project_id.as_deref());
                        hide_quickadd_window(&app);
                        show_main_window(&app, rt.suppress_activation);
                    }
                    Err(e) => {
                        rt.ui.lock().unwrap().error_message = Some(e.to_string());
                    }
                }
            }

            let st = rt.emit_state(&app, true);
            json!({ "task": created_task, "state": st })
        }

        "updateTask" => {
            if let Some(tv) = params.get("task") {
                if let Ok(task) = serde_json::from_value::<TodoTask>(tv.clone()) {
                    if let Ok(Some(existing)) = rt.hub_service.store.get_task(&task.id) {
                        let project_changed = existing.project_id != task.project_id;
                        let new_pid = task.project_id.clone();
                        let old_links: Vec<RemindersTaskLink> = if project_changed {
                            let mut moved_ids = vec![task.id.clone()];
                            if let Ok(desc) = rt.hub_service.store.list_descendant_task_ids(&task.id) {
                                moved_ids.extend(desc);
                            }
                            moved_ids
                                .iter()
                                .filter_map(|id| {
                                    rt.hub_service
                                        .store
                                        .get_reminders_task_link_by_task(id)
                                        .ok()
                                        .flatten()
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                        match rt.hub_service.update_task(task) {
                            Ok(_) => {
                                rt.ui.lock().unwrap().error_message = None;
                                if project_changed {
                                    rt.sync_reminders_after_project_move(&app, old_links, new_pid);
                                } else {
                                    rt.trigger_reminders_sync_if_mapped(&app, new_pid.as_deref());
                                }
                            }
                            Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                        }
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "deleteTask" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                let linked_rem = rt
                    .hub_service
                    .store
                    .get_reminders_task_link_by_task(tid)
                    .ok()
                    .flatten();
                match rt.hub_service.delete_task(tid) {
                    Ok(_) => {
                        let mut ui = rt.ui.lock().unwrap();
                        if ui.selected_task_id.as_deref() == Some(tid) {
                            ui.selected_task_id = None;
                        }
                        ui.error_message = None;
                        drop(ui);
                        if let Some(link) = linked_rem {
                            let sync_svc = Arc::clone(&rt.reminders_sync);
                            tauri::async_runtime::spawn(async move {
                                let _ = tokio::task::spawn_blocking(move || {
                                    sync_svc.delete_reminder_by_id(
                                        &link.reminder_id,
                                        &link.reminder_list_id,
                                    );
                                })
                                .await;
                            });
                        }
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "markTaskDone" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                let pid = rt
                    .hub_service
                    .store
                    .get_task(tid)
                    .ok()
                    .flatten()
                    .and_then(|t| t.project_id);
                match rt.hub_service.mark_task_done(tid, ActionActor::Human) {
                    Ok(_) => {
                        rt.ui.lock().unwrap().error_message = None;
                        rt.trigger_reminders_sync_if_mapped(&app, pid.as_deref());
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "reopenTask" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                let pid = rt
                    .hub_service
                    .store
                    .get_task(tid)
                    .ok()
                    .flatten()
                    .and_then(|t| t.project_id);
                match rt.hub_service.reopen_task(tid, ActionActor::Human) {
                    Ok(_) => {
                        rt.ui.lock().unwrap().error_message = None;
                        rt.trigger_reminders_sync_if_mapped(&app, pid.as_deref());
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "archiveTask" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                let pid = rt
                    .hub_service
                    .store
                    .get_task(tid)
                    .ok()
                    .flatten()
                    .and_then(|t| t.project_id);
                match rt.hub_service.archive_task(tid, ActionActor::Human) {
                    Ok(_) => {
                        rt.ui.lock().unwrap().error_message = None;
                        rt.trigger_reminders_sync_if_mapped(&app, pid.as_deref());
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "addChecklistItem" => {
            if let (Some(tid), Some(text)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("text").and_then(Value::as_str),
            ) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                        task.checklist.push(ChecklistItem::new(trimmed, false));
                        let _ = rt.hub_service.update_task(task);
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "toggleChecklistItem" => {
            if let (Some(tid), Some(iid)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("itemId").and_then(Value::as_str),
            ) {
                if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                    if let Some(item) = task.checklist.iter_mut().find(|c| c.id == iid) {
                        item.done = !item.done;
                        let _ = rt.hub_service.update_task(task);
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "deleteChecklistItem" => {
            if let (Some(tid), Some(iid)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("itemId").and_then(Value::as_str),
            ) {
                if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                    task.checklist.retain(|c| c.id != iid);
                    let _ = rt.hub_service.update_task(task);
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "addTag" => {
            if let (Some(tid), Some(tag)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("tag").and_then(Value::as_str),
            ) {
                let trimmed = tag.trim();
                if !trimmed.is_empty() {
                    if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                        task.tags.push(trimmed.to_string());
                        let _ = rt.hub_service.update_task(task);
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "removeTag" => {
            if let (Some(tid), Some(tag)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("tag").and_then(Value::as_str),
            ) {
                if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                    task.tags.retain(|t| t != tag);
                    let _ = rt.hub_service.update_task(task);
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "addPostActionURL" => {
            if let (Some(tid), Some(url)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("url").and_then(Value::as_str),
            ) {
                let trimmed = url.trim();
                if !trimmed.is_empty() {
                    if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                        task.post_actions.urls.push(trimmed.to_string());
                        match rt.hub_service.update_task(task) {
                            Ok(_) => rt.ui.lock().unwrap().error_message = None,
                            Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                        }
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "removePostActionURL" => {
            if let (Some(tid), Some(url)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("url").and_then(Value::as_str),
            ) {
                if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                    task.post_actions.urls.retain(|u| u != url);
                    let _ = rt.hub_service.update_task(task);
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "setPostActionsAutoOpen" => {
            if let (Some(tid), Some(auto_open)) = (
                params.get("taskId").and_then(Value::as_str),
                params.get("autoOpen").and_then(Value::as_bool),
            ) {
                if let Ok(Some(mut task)) = rt.hub_service.store.get_task(tid) {
                    task.post_actions.auto_open = auto_open;
                    let _ = rt.hub_service.update_task(task);
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        // Sessions
        "dispatchSession" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                let target_id = params.get("targetId").and_then(Value::as_str);
                let prompt = params.get("prompt").and_then(Value::as_str);
                let label = params.get("label").and_then(Value::as_str);
                match rt
                    .hub_service
                    .dispatch_session(tid, target_id, prompt, label, ActionActor::Human)
                    .await
                {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "focusSession" => {
            let focused = if let Some(sid) = params.get("sessionId").and_then(Value::as_str) {
                match rt
                    .hub_service
                    .focus_session(Some(sid), None, None, None)
                    .await
                {
                    Ok((ok, _)) => {
                        rt.ui.lock().unwrap().error_message = None;
                        ok
                    }
                    Err(e) => {
                        rt.ui.lock().unwrap().error_message = Some(e.to_string());
                        false
                    }
                }
            } else {
                false
            };
            json!({ "focused": focused })
        }

        "focusPrimarySession" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                if let Ok(sessions) = rt.hub_service.store.list_sessions(Some(tid)) {
                    let non_ignored: Vec<&AgentSession> =
                        sessions.iter().filter(|s| !s.ignored).collect();
                    let preferred = non_ignored
                        .iter()
                        .find(|s| s.state.is_blocker())
                        .or_else(|| non_ignored.iter().find(|s| s.state == SessionState::Running))
                        .or_else(|| non_ignored.iter().find(|s| s.state == SessionState::Blocked))
                        .or_else(|| non_ignored.first())
                        .copied()
                        .or_else(|| sessions.first());
                    if let Some(sess) = preferred {
                        let _ = rt
                            .hub_service
                            .focus_session(Some(&sess.id), None, None, None)
                            .await;
                    }
                }
            }
            json!({})
        }

        "toggleSessionIgnored" => {
            if let (Some(sid), Some(ignored)) = (
                params.get("sessionId").and_then(Value::as_str),
                params.get("ignored").and_then(Value::as_bool),
            ) {
                let task_id = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match rt
                    .hub_service
                    .toggle_session_ignored_for_task(sid, task_id, ignored)
                {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "unbindSession" => {
            if let Some(sid) = params.get("sessionId").and_then(Value::as_str) {
                let task_id = params
                    .get("taskId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match rt.hub_service.unbind_session_from_task(sid, task_id) {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "renameSession" => {
            if let (Some(sid), Some(label)) = (
                params.get("sessionId").and_then(Value::as_str),
                params.get("label").and_then(Value::as_str),
            ) {
                match rt.hub_service.rename_session(sid, label) {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        // Wild Sessions
        "refreshWildSessions" => {
            rt.ui.lock().unwrap().is_refreshing_wild_sessions = true;
            let _ = rt.emit_state(&app, false);
            match rt.hub_service.refresh_wild_sessions(None).await {
                Ok(_) => rt.ui.lock().unwrap().error_message = None,
                Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
            }
            rt.ui.lock().unwrap().is_refreshing_wild_sessions = false;
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "bindWildSession" => {
            if let (Some(sid), Some(tid)) = (
                params.get("sessionId").and_then(Value::as_str),
                params.get("taskId").and_then(Value::as_str),
            ) {
                let label = params.get("label").and_then(Value::as_str);
                match rt.hub_service.attach_wild_session(
                    Some(sid),
                    None,
                    None,
                    Some(tid),
                    None,
                    None,
                    "",
                    TaskPriority::P2,
                    &[],
                    label,
                    None,
                    None,
                    None,
                    None,
                ) {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "convertWildSessionToTodo" => {
            if let (Some(sid), Some(title)) = (
                params.get("sessionId").and_then(Value::as_str),
                params.get("title").and_then(Value::as_str),
            ) {
                let pid = params.get("projectId").and_then(Value::as_str);
                let prio = params
                    .get("priority")
                    .and_then(Value::as_str)
                    .and_then(TaskPriority::parse)
                    .unwrap_or(TaskPriority::P2);
                match rt.hub_service.attach_wild_session(
                    Some(sid),
                    None,
                    None,
                    None,
                    Some(title),
                    pid,
                    "",
                    prio,
                    &[],
                    None,
                    None,
                    None,
                    None,
                    None,
                ) {
                    Ok(attached) => {
                        let pid_created = attached.task.project_id.clone();
                        let mut ui = rt.ui.lock().unwrap();
                        ui.selected_task_id = Some(attached.task.id);
                        ui.selected_destination = match pid_created.clone() {
                            Some(pid) => WebSidebarDestination::Project { project_id: pid },
                            None => WebSidebarDestination::Inbox,
                        };
                        ui.error_message = None;
                        drop(ui);
                        rt.trigger_reminders_sync_if_mapped(&app, pid_created.as_deref());
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, true)).unwrap_or(json!({}))
        }

        // Rules & Hooks & URLs
        "upsertRule" => {
            if let Some(rv) = params.get("rule") {
                if let Ok(rule) = serde_json::from_value::<HandoffRule>(rv.clone()) {
                    match rt.hub_service.upsert_rule(rule) {
                        Ok(_) => rt.ui.lock().unwrap().error_message = None,
                        Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "deleteRule" => {
            if let Some(rid) = params.get("ruleId").and_then(Value::as_str) {
                match rt.hub_service.delete_rule(rid) {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "refreshCodexHooksStatus" => {
            let status = rt.hub_service.codex_hooks_status(None, None);
            rt.ui.lock().unwrap().codex_hooks_status = Some(status);
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "installCodexHooks" => {
            match rt.hub_service.install_codex_hooks(None, None) {
                Ok(res) => {
                    let status = rt.hub_service.codex_hooks_status(None, None);
                    let mut ui = rt.ui.lock().unwrap();
                    ui.last_hooks_install_result = Some(res);
                    ui.codex_hooks_status = Some(status);
                    ui.error_message = None;
                }
                Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "refreshAntigravityHooksStatus" => {
            let status = rt.hub_service.antigravity_hooks_status(None, None);
            rt.ui.lock().unwrap().antigravity_hooks_status = Some(status);
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "installAntigravityHooks" => {
            match rt.hub_service.install_antigravity_hooks(None, None) {
                Ok(res) => {
                    let status = rt.hub_service.antigravity_hooks_status(None, None);
                    let mut ui = rt.ui.lock().unwrap();
                    ui.last_antigravity_hooks_install_result = Some(res);
                    ui.antigravity_hooks_status = Some(status);
                    ui.error_message = None;
                }
                Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "inspectRemoteHosts" => {
            rt.ui.lock().unwrap().is_inspecting_remote_hosts = true;
            let _ = rt.emit_state(&app, false);
            let statuses = rt.hub_service.inspect_remote_hosts().await;
            {
                let mut ui = rt.ui.lock().unwrap();
                ui.remote_hosts = statuses;
                ui.is_inspecting_remote_hosts = false;
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "installRemoteHost" => {
            if let Some(host) = params.get("host").and_then(Value::as_str) {
                rt.ui.lock().unwrap().installing_remote_host = Some(host.to_string());
                let _ = rt.emit_state(&app, false);
                match rt.hub_service.install_remote_host_bridge(host).await {
                    Ok(_) => {
                        rt.ui.lock().unwrap().error_message = None;
                    }
                    Err(e) => {
                        rt.ui.lock().unwrap().error_message = Some(e.to_string());
                    }
                }
                let statuses = rt.hub_service.inspect_remote_hosts().await;
                let mut ui = rt.ui.lock().unwrap();
                ui.remote_hosts = statuses;
                ui.installing_remote_host = None;
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "reconnectRemoteTunnel" => {
            if let Some(host) = params.get("host").and_then(Value::as_str) {
                rt.hub_service.reconnect_remote_tunnel(host);
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "openURL" => {
            let opened = if let Some(raw) = params.get("url").and_then(Value::as_str) {
                if let Some(valid) = UrlExtractor::validate_explicit_url(raw) {
                    rt.url_opener.open(&valid).await
                } else {
                    rt.ui.lock().unwrap().error_message = Some(format!("Invalid URL: {raw}"));
                    false
                }
            } else {
                false
            };
            json!({ "opened": opened })
        }

        "openPrimaryFollowUpURL" => {
            if let Some(tid) = params.get("taskId").and_then(Value::as_str) {
                if let Ok(Some(task)) = rt.hub_service.store.get_task(tid) {
                    let proj_urls = task
                        .project_id
                        .as_deref()
                        .and_then(|pid| rt.hub_service.store.get_project(pid).ok().flatten())
                        .map(|p| p.post_actions.urls)
                        .unwrap_or_default();
                    let sess_urls: Vec<String> = rt
                        .hub_service
                        .store
                        .list_sessions(Some(&task.id))
                        .unwrap_or_default()
                        .into_iter()
                        .flat_map(|s| s.extracted_urls)
                        .collect();
                    let merged = UrlExtractor::merge_and_deduplicate(&[
                        &task.post_actions.urls,
                        &sess_urls,
                        &proj_urls,
                    ]);
                    if let Some(first) = merged.first() {
                        let _ = rt.url_opener.open(first).await;
                    }
                }
            }
            json!({})
        }

        // Apple Reminders Bidirectional Sync
        "remindersRequestAccess" => {
            let sync_svc = Arc::clone(&rt.reminders_sync);
            let store = rt.hub_service.store.clone();
            let _ = tokio::task::spawn_blocking(move || sync_svc.request_access(&store)).await;
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "remindersRefreshLists" => {
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "remindersSetMapping" => {
            if let (Some(pid), Some(list_id), Some(list_name)) = (
                params.get("projectId").and_then(Value::as_str),
                params.get("reminderListId").and_then(Value::as_str),
                params.get("reminderListName").and_then(Value::as_str),
            ) {
                let enabled = params
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let prev_synced = rt
                    .hub_service
                    .store
                    .list_reminders_mappings()
                    .ok()
                    .and_then(|ms| {
                        ms.into_iter()
                            .find(|m| m.project_id == pid && m.reminder_list_id == list_id)
                            .and_then(|m| m.last_synced_at)
                    });
                let mapping = RemindersProjectMapping {
                    project_id: pid.to_string(),
                    reminder_list_id: list_id.to_string(),
                    reminder_list_name: list_name.to_string(),
                    enabled,
                    last_synced_at: prev_synced,
                };
                match rt.hub_service.store.upsert_reminders_mapping(&mapping) {
                    Ok(_) => {
                        rt.ui.lock().unwrap().error_message = None;
                        if enabled {
                            rt.trigger_reminders_sync_if_mapped(&app, Some(pid));
                        }
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "remindersCreateListAndMap" => {
            if let (Some(pid), Some(list_name)) = (
                params.get("projectId").and_then(Value::as_str),
                params.get("listName").and_then(Value::as_str),
            ) {
                let trimmed = list_name.trim().to_string();
                if !trimmed.is_empty() {
                    let sync_svc = Arc::clone(&rt.reminders_sync);
                    let store = rt.hub_service.store.clone();
                    let pid_owned = pid.to_string();
                    match tokio::task::spawn_blocking(move || {
                        sync_svc.create_list_and_map(&store, &pid_owned, &trimmed)
                    })
                    .await
                    {
                        Ok(Ok(_)) => {
                            rt.ui.lock().unwrap().error_message = None;
                            rt.trigger_reminders_sync_if_mapped(&app, Some(pid));
                        }
                        Ok(Err(e)) => rt.ui.lock().unwrap().error_message = Some(e),
                        Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                    }
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "remindersRemoveMapping" => {
            if let Some(pid) = params.get("projectId").and_then(Value::as_str) {
                match rt.hub_service.store.delete_reminders_mapping(pid) {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "remindersSyncNow" => {
            let only_pid = params
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::to_string);
            rt.ui.lock().unwrap().is_syncing_reminders = true;
            let _ = rt.emit_state(&app, false);
            let sync_svc = Arc::clone(&rt.reminders_sync);
            let hub = Arc::clone(&rt.hub_service);
            let sync_res = tokio::task::spawn_blocking(move || match only_pid.as_deref() {
                Some(pid) => sync_svc.sync_project(&hub, pid),
                None => sync_svc.sync_all(&hub),
            })
            .await
            .ok();
            {
                let mut ui = rt.ui.lock().unwrap();
                ui.is_syncing_reminders = false;
                if let Some(ref res) = sync_res {
                    if let Some(first_err) = res.errors.first() {
                        ui.error_message = Some(first_err.clone());
                    } else {
                        ui.error_message = None;
                    }
                }
            }
            let st = rt.emit_state(&app, false);
            json!({ "result": sync_res, "state": st })
        }

        "discoverTargetsPreview" => {
            let agent = params
                .get("agentType")
                .and_then(Value::as_str)
                .and_then(AgentType::parse);
            let (targets, warnings) = rt.hub_service.discover_targets_preview(agent).await;
            let warn_dtos: Vec<WebAdapterWarningDTO> = warnings.iter().map(Into::into).collect();
            json!({ "targets": targets, "warnings": warn_dtos })
        }

        "importSelectedTargets" => {
            rt.ui.lock().unwrap().is_importing_targets = true;
            let _ = rt.emit_state(&app, false);
            let into_project_id = params
                .get("intoProjectId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let create_projects = if into_project_id.is_some() {
                false
            } else {
                params
                    .get("createProjects")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
            };
            let selected: Vec<DiscoveredTarget> = params
                .get("targets")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if !selected.is_empty() {
                match rt
                    .hub_service
                    .import_targets(
                        None,
                        into_project_id.as_deref(),
                        create_projects,
                        Some(selected),
                    )
                    .await
                {
                    Ok((res, warnings)) => {
                        let mut ui = rt.ui.lock().unwrap();
                        ui.last_import_warnings = warnings;
                        ui.last_import_summary = Some(match ui.language {
                            AppLanguage::ZhHans => format!(
                                "已导入 {} 个项目、{} 个目标",
                                res.created_project_count, res.created_target_count
                            ),
                            AppLanguage::En => format!(
                                "Imported {} project(s), {} target(s)",
                                res.created_project_count, res.created_target_count
                            ),
                        });
                        ui.error_message = None;
                    }
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            rt.ui.lock().unwrap().is_importing_targets = false;
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "checkPermissions" => {
            let codex_st = rt.hub_service.codex_hooks_status(None, None);
            let agy_st = rt.hub_service.antigravity_hooks_status(None, None);
            let notif_st = tokio::task::spawn_blocking(macos_notifications_auth_status)
                .await
                .unwrap_or_else(|_| "unsupported".to_string());
            let mut ui = rt.ui.lock().unwrap();
            ui.codex_hooks_status = Some(codex_st);
            ui.antigravity_hooks_status = Some(agy_st);
            ui.notification_auth_status = notif_st;
            drop(ui);
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "requestNotificationPermission" => {
            let current = tokio::task::spawn_blocking(macos_notifications_auth_status)
                .await
                .unwrap_or_else(|_| "unsupported".to_string());
            #[cfg(target_os = "macos")]
            let next_status = if current == "denied" {
                let _ = std::process::Command::new("/usr/bin/open")
                    .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
                    .spawn();
                current
            } else {
                tokio::task::spawn_blocking(macos_notifications_request_auth)
                    .await
                    .unwrap_or_else(|_| "unsupported".to_string())
            };
            #[cfg(windows)]
            let next_status = {
                let _ = tokio::task::spawn_blocking(|| {
                    tether_core::handoff::open_url_windows("ms-settings:notifications")
                })
                .await;
                current
            };
            #[cfg(all(not(target_os = "macos"), not(windows)))]
            let next_status = current;
            rt.ui.lock().unwrap().notification_auth_status = next_status;
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "setAiNotificationSummary" => {
            if let Some(enabled) = params.get("enabled").and_then(Value::as_bool) {
                match rt
                    .hub_service
                    .store
                    .set_ai_notification_summary_enabled(enabled)
                {
                    Ok(_) => rt.ui.lock().unwrap().error_message = None,
                    Err(e) => rt.ui.lock().unwrap().error_message = Some(e.to_string()),
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "sendTestNotification" => {
            let lang = rt.ui.lock().unwrap().language;
            let os_label = if cfg!(windows) {
                "Windows"
            } else if cfg!(target_os = "macos") {
                "macOS"
            } else {
                "Desktop"
            };
            let (title, subtitle, body) = match lang {
                AppLanguage::ZhHans => (
                    "Tether 通知测试".to_string(),
                    "系统通知链路正常".to_string(),
                    format!("当你配置的触发时机命中时，Tether 将像这样向你发送 {os_label} 原生通知。"),
                ),
                AppLanguage::En => (
                    "Tether Test Notification".to_string(),
                    format!("Native {os_label} notifications active"),
                    "Tether will deliver alerts like this whenever your enabled trigger timings fire.".to_string(),
                ),
            };
            let (auth_status, deliver_res) = tokio::task::spawn_blocking(move || {
                let mut st = macos_notifications_auth_status();
                if st == "not_determined" {
                    st = macos_notifications_request_auth();
                }
                if st == "denied" {
                    return (
                        st,
                        Err(format!("{os_label} notifications are denied for Tether. Enable them in System Settings → Notifications → Tether.")),
                    );
                }
                let payload = NotificationPayload {
                    identifier: format!("tether-test-{}", new_uuid()),
                    category_identifier: NotificationPayload::DEFAULT_CATEGORY_IDENTIFIER.to_string(),
                    title,
                    subtitle: Some(subtitle),
                    body,
                    mode: NotifyMode::Persistent,
                    sound: true,
                    trigger: HandoffTrigger::OnWaitingInput,
                    task_id: None,
                    session_id: None,
                    primary_url: None,
                    click_to_open_urls: Vec::new(),
                };
                let res = macos_notifications_deliver(&payload);
                (st, res)
            })
            .await
            .unwrap_or_else(|e| ("unsupported".to_string(), Err(e.to_string())));

            rt.ui.lock().unwrap().notification_auth_status = auth_status.clone();
            let st = rt.emit_state(&app, false);
            match deliver_res {
                Ok(()) => json!({ "ok": true, "auth_status": auth_status, "error": null, "state": st }),
                Err(err) => json!({ "ok": false, "auth_status": auth_status, "error": err, "state": st }),
            }
        }

        "requestAccessibilityPermission" => {
            #[cfg(target_os = "macos")]
            {
                let trusted = tokio::task::spawn_blocking(macos_request_accessibility_prompt)
                    .await
                    .unwrap_or(false);
                if !trusted {
                    let _ = std::process::Command::new("/usr/bin/open")
                        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
                        .spawn();
                }
            }
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "setOnboardingCompleted" => {
            let completed = params
                .get("completed")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            rt.ui.lock().unwrap().onboarding_completed = completed;
            rt.prefs.write_string(
                PreferencesStore::KEY_ONBOARDING_COMPLETED,
                if completed { "true" } else { "false" },
            );
            serde_json::to_value(rt.emit_state(&app, false)).unwrap_or(json!({}))
        }

        "checkForUpdates" => {
            let current_version = env!("CARGO_PKG_VERSION").to_string();
            match app.updater() {
                Ok(updater) => match updater.check().await {
                    Ok(Some(update)) => json!({
                        "current_version": current_version,
                        "available": true,
                        "version": update.version,
                        "date": update.date.map(|d| d.to_string()),
                        "body": update.body,
                        "error": null,
                    }),
                    Ok(None) => json!({
                        "current_version": current_version,
                        "available": false,
                        "version": null,
                        "date": null,
                        "body": null,
                        "error": null,
                    }),
                    Err(e) => json!({
                        "current_version": current_version,
                        "available": false,
                        "version": null,
                        "date": null,
                        "body": null,
                        "error": e.to_string(),
                    }),
                },
                Err(e) => json!({
                    "current_version": current_version,
                    "available": false,
                    "version": null,
                    "date": null,
                    "body": null,
                    "error": e.to_string(),
                }),
            }
        }

        "installUpdate" => {
            let updater = match app.updater() {
                Ok(u) => u,
                Err(e) => return Ok(json!({ "ok": false, "error": e.to_string() })),
            };
            let update = match updater.check().await {
                Ok(Some(u)) => u,
                Ok(None) => return Ok(json!({ "ok": false, "error": "Already up to date." })),
                Err(e) => return Ok(json!({ "ok": false, "error": e.to_string() })),
            };

            let app_progress = app.clone();
            let app_finish = app.clone();
            let downloaded_acc = Arc::new(AtomicU64::new(0));
            let downloaded_cb = Arc::clone(&downloaded_acc);

            let install_res = update
                .download_and_install(
                    move |chunk_len, content_len| {
                        let total_downloaded =
                            downloaded_cb.fetch_add(chunk_len as u64, Ordering::Relaxed)
                                + chunk_len as u64;
                        let _ = app_progress.emit(
                            "tether-event",
                            json!({
                                "type": "updateProgress",
                                "payload": {
                                    "phase": "downloading",
                                    "downloaded": total_downloaded,
                                    "total": content_len,
                                }
                            }),
                        );
                    },
                    move || {
                        let _ = app_finish.emit(
                            "tether-event",
                            json!({
                                "type": "updateProgress",
                                "payload": {
                                    "phase": "installing",
                                }
                            }),
                        );
                    },
                )
                .await;

            match install_res {
                Ok(()) => {
                    let _ = app.emit(
                        "tether-event",
                        json!({
                            "type": "updateProgress",
                            "payload": {
                                "phase": "restarting",
                            }
                        }),
                    );
                    rt.shutdown();
                    app.restart();
                }
                Err(e) => json!({ "ok": false, "error": e.to_string() }),
            }
        }

        _ => serde_json::to_value(rt.build_state_dto(false)).unwrap_or(json!({})),
    };

    Ok(value)
}
