use crate::domain::{PostActions, TaskPriority, TaskStatus, TetherTime, Timestamp, TodoTask};
use crate::ipc::HubService;
use crate::state_machine::ActionActor;
use crate::storage::TetherStore;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
#[cfg(target_os = "macos")]
use std::ffi::{CStr, CString};
#[cfg(target_os = "macos")]
use std::os::raw::c_char;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
extern "C" {
    fn tether_ax_is_trusted() -> std::os::raw::c_int;
    fn tether_ax_request_prompt() -> std::os::raw::c_int;
    fn tether_ek_free_string(ptr: *mut c_char);
    fn tether_ek_auth_status() -> *mut c_char;
    fn tether_ek_request_access() -> *mut c_char;
    fn tether_ek_list_lists() -> *mut c_char;
    fn tether_ek_create_list(title: *const c_char) -> *mut c_char;
    fn tether_ek_fetch_reminders(list_id: *const c_char) -> *mut c_char;
    fn tether_ek_upsert_reminder(json: *const c_char) -> *mut c_char;
    fn tether_ek_delete_reminder(rem_id: *const c_char, list_id: *const c_char) -> *mut c_char;
}

pub fn macos_accessibility_trusted() -> bool {
    if std::env::var("TETHER_E2E_ISOLATED").is_ok_and(|v| v.trim() == "1") {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        unsafe { tether_ax_is_trusted() != 0 }
    }
    #[cfg(windows)]
    {
        // Windows does not require an OS-level Accessibility permission toggle for Win32 window focus.
        true
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        false
    }
}

pub fn macos_request_accessibility_prompt() -> bool {
    if std::env::var("TETHER_E2E_ISOLATED").is_ok_and(|v| v.trim() == "1") {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        unsafe { tether_ax_request_prompt() != 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
fn take_c_string(ptr: *mut c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    unsafe { tether_ek_free_string(ptr) };
    s
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemindersAuthStatus {
    Authorized,
    #[default]
    NotDetermined,
    Denied,
    Restricted,
    Unsupported,
}

impl RemindersAuthStatus {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "authorized" => Self::Authorized,
            "denied" => Self::Denied,
            "restricted" => Self::Restricted,
            "unsupported" => Self::Unsupported,
            _ => Self::NotDetermined,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderListInfo {
    pub id: String,
    pub title: String,
    #[serde(default = "default_list_color")]
    pub color: String,
}

fn default_list_color() -> String {
    "#71717a".to_string()
}

fn deserialize_bool_lenient<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct BoolOrIntVisitor;
    impl<'de> serde::de::Visitor<'de> for BoolOrIntVisitor {
        type Value = bool;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a boolean or 0/1 integer")
        }
        fn visit_bool<E>(self, v: bool) -> Result<bool, E> {
            Ok(v)
        }
        fn visit_i64<E>(self, v: i64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_u64<E>(self, v: u64) -> Result<bool, E> {
            Ok(v != 0)
        }
    }
    deserializer.deserialize_any(BoolOrIntVisitor)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderItem {
    pub id: String,
    #[serde(default)]
    pub local_id: Option<String>,
    pub list_id: String,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default, deserialize_with = "deserialize_bool_lenient")]
    pub completed: bool,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub due_at: Option<String>,
    #[serde(default)]
    pub modified_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemindersProjectMapping {
    pub project_id: String,
    pub reminder_list_id: String,
    pub reminder_list_name: String,
    pub enabled: bool,
    pub last_synced_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemindersTaskLink {
    pub task_id: String,
    pub reminder_id: String,
    pub reminder_list_id: String,
    pub last_tether_done: bool,
    pub last_reminder_completed: bool,
    pub last_synced_title: String,
    pub last_synced_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemindersSyncResult {
    pub synced_projects: usize,
    pub pushed_to_reminders: usize,
    pub pulled_from_reminders: usize,
    pub status_synced_to_reminders: usize,
    pub status_synced_from_reminders: usize,
    pub errors: Vec<String>,
    pub synced_at: String,
}

impl RemindersSyncResult {
    pub fn has_changes(&self) -> bool {
        self.pushed_to_reminders > 0
            || self.pulled_from_reminders > 0
            || self.status_synced_to_reminders > 0
            || self.status_synced_from_reminders > 0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemindersStateSnapshot {
    pub auth_status: RemindersAuthStatus,
    pub lists: Vec<ReminderListInfo>,
    pub mappings: Vec<RemindersProjectMapping>,
    pub last_sync_result: Option<RemindersSyncResult>,
    pub is_syncing: bool,
}

pub trait RemindersBackend: Send + Sync {
    fn auth_status(&self) -> RemindersAuthStatus;
    fn request_access(&self) -> RemindersAuthStatus;
    fn list_lists(&self) -> Result<Vec<ReminderListInfo>, String>;
    fn create_list(&self, title: &str) -> Result<ReminderListInfo, String>;
    fn fetch_reminders(&self, list_id: &str) -> Result<Vec<ReminderItem>, String>;
    fn upsert_reminder(&self, item: &ReminderItem) -> Result<ReminderItem, String>;
    fn delete_reminder(&self, reminder_id: &str, list_id: &str) -> Result<bool, String>;
}

#[derive(Debug, Default)]
pub struct MacOsEventKitRemindersBackend;

impl MacOsEventKitRemindersBackend {
    fn is_isolated() -> bool {
        std::env::var("TETHER_E2E_ISOLATED").is_ok_and(|v| v.trim() == "1")
    }
}

impl RemindersBackend for MacOsEventKitRemindersBackend {
    fn auth_status(&self) -> RemindersAuthStatus {
        if Self::is_isolated() {
            return RemindersAuthStatus::NotDetermined;
        }
        #[cfg(target_os = "macos")]
        {
            RemindersAuthStatus::parse(&take_c_string(unsafe { tether_ek_auth_status() }))
        }
        #[cfg(not(target_os = "macos"))]
        {
            RemindersAuthStatus::Unsupported
        }
    }

    fn request_access(&self) -> RemindersAuthStatus {
        if Self::is_isolated() {
            return RemindersAuthStatus::Denied;
        }
        #[cfg(target_os = "macos")]
        {
            RemindersAuthStatus::parse(&take_c_string(unsafe { tether_ek_request_access() }))
        }
        #[cfg(not(target_os = "macos"))]
        {
            RemindersAuthStatus::Unsupported
        }
    }

    fn list_lists(&self) -> Result<Vec<ReminderListInfo>, String> {
        if Self::is_isolated() {
            return Ok(Vec::new());
        }
        #[cfg(target_os = "macos")]
        {
            let raw = take_c_string(unsafe { tether_ek_list_lists() });
            serde_json::from_str(&raw).map_err(|e| format!("Invalid reminder lists JSON: {e}"))
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(Vec::new())
        }
    }

    fn create_list(&self, title: &str) -> Result<ReminderListInfo, String> {
        if Self::is_isolated() {
            return Err("Reminders disabled in isolated test mode".to_string());
        }
        #[cfg(target_os = "macos")]
        {
            let c_title = CString::new(title).map_err(|e| e.to_string())?;
            let raw = take_c_string(unsafe { tether_ek_create_list(c_title.as_ptr()) });
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| format!("Invalid create_list JSON: {e}"))?;
            if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
                return Err(err.to_string());
            }
            serde_json::from_value(val).map_err(|e| e.to_string())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = title;
            Err("Reminders unsupported on this OS".to_string())
        }
    }

    fn fetch_reminders(&self, list_id: &str) -> Result<Vec<ReminderItem>, String> {
        if Self::is_isolated() {
            return Ok(Vec::new());
        }
        #[cfg(target_os = "macos")]
        {
            let c_list = CString::new(list_id).map_err(|e| e.to_string())?;
            let raw = take_c_string(unsafe { tether_ek_fetch_reminders(c_list.as_ptr()) });
            serde_json::from_str(&raw).map_err(|e| format!("Invalid reminders JSON: {e}"))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = list_id;
            Ok(Vec::new())
        }
    }

    fn upsert_reminder(&self, item: &ReminderItem) -> Result<ReminderItem, String> {
        if Self::is_isolated() {
            return Err("Reminders disabled in isolated test mode".to_string());
        }
        #[cfg(target_os = "macos")]
        {
            let payload = serde_json::to_string(item).map_err(|e| e.to_string())?;
            let c_json = CString::new(payload).map_err(|e| e.to_string())?;
            let raw = take_c_string(unsafe { tether_ek_upsert_reminder(c_json.as_ptr()) });
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| format!("Invalid upsert JSON: {e}"))?;
            if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
                return Err(err.to_string());
            }
            serde_json::from_value(val).map_err(|e| e.to_string())
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = item;
            Err("Reminders unsupported on this OS".to_string())
        }
    }

    fn delete_reminder(&self, reminder_id: &str, list_id: &str) -> Result<bool, String> {
        if Self::is_isolated() {
            return Ok(false);
        }
        #[cfg(target_os = "macos")]
        {
            let c_rem = CString::new(reminder_id).map_err(|e| e.to_string())?;
            let c_list = CString::new(list_id).map_err(|e| e.to_string())?;
            let raw = take_c_string(unsafe { tether_ek_delete_reminder(c_rem.as_ptr(), c_list.as_ptr()) });
            let val: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
            Ok(val
                .get("deleted")
                .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
                .unwrap_or(false))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (reminder_id, list_id);
            Ok(false)
        }
    }
}

pub fn tether_priority_to_ek(priority: TaskPriority) -> i64 {
    match priority {
        TaskPriority::P0 => 1,
        TaskPriority::P1 => 3,
        TaskPriority::P2 => 5,
        TaskPriority::P3 => 9,
    }
}

pub fn ek_priority_to_tether(ek_priority: i64) -> TaskPriority {
    match ek_priority {
        1 => TaskPriority::P0,
        2..=4 => TaskPriority::P1,
        5..=6 => TaskPriority::P2,
        7..=9 => TaskPriority::P3,
        _ => TaskPriority::P2,
    }
}

pub struct RemindersSyncService {
    backend: Arc<dyn RemindersBackend>,
    last_sync_result: Mutex<Option<RemindersSyncResult>>,
    sync_lock: Mutex<()>,
}

impl RemindersSyncService {
    pub fn new(backend: Arc<dyn RemindersBackend>) -> Self {
        Self {
            backend,
            last_sync_result: Mutex::new(None),
            sync_lock: Mutex::new(()),
        }
    }

    pub fn macos_default() -> Self {
        Self::new(Arc::new(MacOsEventKitRemindersBackend))
    }

    pub fn snapshot(&self, store: &TetherStore, is_syncing: bool) -> RemindersStateSnapshot {
        let auth_status = self.backend.auth_status();
        let lists = if auth_status == RemindersAuthStatus::Authorized {
            self.backend.list_lists().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mappings = store.list_reminders_mappings().unwrap_or_default();
        let last_sync_result = self.last_sync_result.lock().unwrap().clone();
        RemindersStateSnapshot {
            auth_status,
            lists,
            mappings,
            last_sync_result,
            is_syncing,
        }
    }

    pub fn request_access(&self, store: &TetherStore) -> RemindersStateSnapshot {
        let _ = self.backend.request_access();
        self.snapshot(store, false)
    }

    pub fn create_list_and_map(
        &self,
        store: &TetherStore,
        project_id: &str,
        list_name: &str,
    ) -> Result<RemindersProjectMapping, String> {
        let created = self.backend.create_list(list_name)?;
        let mapping = RemindersProjectMapping {
            project_id: project_id.to_string(),
            reminder_list_id: created.id,
            reminder_list_name: created.title,
            enabled: true,
            last_synced_at: None,
        };
        store
            .upsert_reminders_mapping(&mapping)
            .map_err(|e| e.to_string())?;
        Ok(mapping)
    }

    pub fn delete_linked_reminder_for_task(&self, store: &TetherStore, task_id: &str) {
        if self.backend.auth_status() != RemindersAuthStatus::Authorized {
            return;
        }
        if let Ok(Some(link)) = store.get_reminders_task_link_by_task(task_id) {
            let _ = self
                .backend
                .delete_reminder(&link.reminder_id, &link.reminder_list_id);
            let _ = store.delete_reminders_task_link(task_id);
        }
    }

    pub fn delete_reminder_by_id(&self, reminder_id: &str, list_id: &str) -> bool {
        if self.backend.auth_status() != RemindersAuthStatus::Authorized {
            return false;
        }
        self.backend.delete_reminder(reminder_id, list_id).is_ok()
    }

    pub fn sync_all(&self, hub_service: &HubService) -> RemindersSyncResult {
        self.sync_filtered(hub_service, None)
    }

    pub fn sync_project(&self, hub_service: &HubService, project_id: &str) -> RemindersSyncResult {
        self.sync_filtered(hub_service, Some(project_id))
    }

    fn sync_filtered(
        &self,
        hub_service: &HubService,
        only_project_id: Option<&str>,
    ) -> RemindersSyncResult {
        let _guard = self.sync_lock.lock().unwrap();
        let now = TetherTime::now();
        let now_iso = TetherTime::format_iso8601(now);
        let mut result = RemindersSyncResult {
            synced_at: now_iso.clone(),
            ..Default::default()
        };

        if self.backend.auth_status() != RemindersAuthStatus::Authorized {
            return result;
        }

        let mappings = match hub_service.store.list_reminders_mappings() {
            Ok(m) => m,
            Err(e) => {
                result.errors.push(e.to_string());
                return result;
            }
        };

        for mut mapping in mappings {
            if !mapping.enabled {
                continue;
            }
            if let Some(pid) = only_project_id {
                if mapping.project_id != pid {
                    continue;
                }
            }
            if let Err(err) = self.sync_single_mapping(hub_service, &mut mapping, now, &mut result) {
                result.errors.push(err);
            } else {
                mapping.last_synced_at = Some(now_iso.clone());
                let _ = hub_service.store.upsert_reminders_mapping(&mapping);
                result.synced_projects += 1;
            }
        }

        *self.last_sync_result.lock().unwrap() = Some(result.clone());
        result
    }

    fn sync_single_mapping(
        &self,
        hub_service: &HubService,
        mapping: &mut RemindersProjectMapping,
        now: Timestamp,
        result: &mut RemindersSyncResult,
    ) -> Result<(), String> {
        let now_iso = TetherTime::format_iso8601(now);
        let reminders = self.backend.fetch_reminders(&mapping.reminder_list_id)?;
        let tasks = hub_service
            .store
            .list_tasks(Some(&mapping.project_id), false, None, true)
            .map_err(|e| e.to_string())?;
        let existing_links = hub_service
            .store
            .list_reminders_task_links(Some(&mapping.reminder_list_id))
            .map_err(|e| e.to_string())?;

        let rem_by_id: HashMap<String, ReminderItem> = reminders
            .iter()
            .map(|r| (r.id.clone(), r.clone()))
            .collect();
        let task_by_id: HashMap<String, TodoTask> = tasks
            .iter()
            .map(|t| (t.id.clone(), t.clone()))
            .collect();

        let mut linked_task_ids: HashSet<String> = HashSet::new();
        let mut linked_rem_ids: HashSet<String> = HashSet::new();

        // 1. Reconcile existing links (bidirectional status & title/notes/due sync)
        for link in existing_links {
            let task_opt = task_by_id.get(&link.task_id);
            let rem_opt = rem_by_id.get(&link.reminder_id);

            match (task_opt, rem_opt) {
                (Some(task), Some(rem)) => {
                    linked_task_ids.insert(task.id.clone());
                    linked_rem_ids.insert(rem.id.clone());

                    let tether_done = matches!(task.status, TaskStatus::Done | TaskStatus::Archived);
                    let rem_done = rem.completed;

                    let tether_status_changed = tether_done != link.last_tether_done;
                    let rem_status_changed = rem_done != link.last_reminder_completed;
                    let tether_title_changed = task.title != link.last_synced_title;
                    let rem_title_changed = rem.title != link.last_synced_title && !rem.title.trim().is_empty();

                    let mut final_tether_done = tether_done;
                    let mut final_rem_done = rem_done;
                    let mut final_title = task.title.clone();

                    // Resolve status bidirectionally
                    if tether_done != rem_done {
                        let prefer_tether = if tether_status_changed && !rem_status_changed {
                            true
                        } else if rem_status_changed && !tether_status_changed {
                            false
                        } else {
                            let rem_mod = rem
                                .modified_at
                                .as_deref()
                                .and_then(TetherTime::parse_iso8601);
                            rem_mod.is_none_or(|m| task.updated_at >= m)
                        };

                        if prefer_tether {
                            let mut updated_rem = rem.clone();
                            updated_rem.completed = tether_done;
                            updated_rem.title = task.title.clone();
                            updated_rem.notes = task.description.clone();
                            updated_rem.priority = tether_priority_to_ek(task.priority);
                            updated_rem.due_at = task.due_at.map(TetherTime::format_iso8601);
                            let saved = self.backend.upsert_reminder(&updated_rem)?;
                            final_rem_done = saved.completed;
                            result.status_synced_to_reminders += 1;
                        } else {
                            if rem_done {
                                let _ = hub_service.mark_task_done(&task.id, ActionActor::Human);
                            } else {
                                let _ = hub_service.reopen_task(&task.id, ActionActor::Human);
                            }
                            final_tether_done = rem_done;
                            result.status_synced_from_reminders += 1;
                        }
                    } else if tether_title_changed && !rem_title_changed {
                        let mut updated_rem = rem.clone();
                        updated_rem.title = task.title.clone();
                        updated_rem.notes = task.description.clone();
                        updated_rem.priority = tether_priority_to_ek(task.priority);
                        updated_rem.due_at = task.due_at.map(TetherTime::format_iso8601);
                        let _ = self.backend.upsert_reminder(&updated_rem)?;
                        result.pushed_to_reminders += 1;
                    } else if rem_title_changed && !tether_title_changed {
                        let mut updated_task = task.clone();
                        updated_task.title = rem.title.trim().to_string();
                        if !rem.notes.is_empty() {
                            updated_task.description = rem.notes.clone();
                        }
                        if let Some(due_str) = &rem.due_at {
                            updated_task.due_at = TetherTime::parse_iso8601(due_str);
                        }
                        final_title = updated_task.title.clone();
                        let _ = hub_service.update_task(updated_task);
                        result.pulled_from_reminders += 1;
                    }

                    let new_link = RemindersTaskLink {
                        task_id: task.id.clone(),
                        reminder_id: rem.id.clone(),
                        reminder_list_id: mapping.reminder_list_id.clone(),
                        last_tether_done: final_tether_done,
                        last_reminder_completed: final_rem_done,
                        last_synced_title: final_title,
                        last_synced_at: now_iso.clone(),
                    };
                    let _ = hub_service.store.upsert_reminders_task_link(&new_link);
                }
                (Some(task), None) => {
                    // Reminder deleted externally; clean up link
                    linked_task_ids.insert(task.id.clone());
                    let _ = hub_service.store.delete_reminders_task_link(&link.task_id);
                }
                (None, Some(rem)) => {
                    // Task was moved out of this project (or deleted in Tether).
                    // Mark reminder as handled so Step 3 never re-imports a duplicate back into this project,
                    // and delete the stale reminder from the old Reminders list.
                    linked_rem_ids.insert(rem.id.clone());
                    match self.backend.delete_reminder(&rem.id, &mapping.reminder_list_id) {
                        Ok(_) => {
                            let _ = hub_service.store.delete_reminders_task_link(&link.task_id);
                        }
                        Err(err) => {
                            result.errors.push(format!(
                                "Failed to remove moved/deleted reminder '{}': {}",
                                rem.title, err
                            ));
                        }
                    }
                }
                (None, None) => {
                    let _ = hub_service.store.delete_reminders_task_link(&link.task_id);
                }
            }
        }

        // 2. Push unlinked Tether tasks in this project -> Apple Reminders
        for task in &tasks {
            if linked_task_ids.contains(&task.id) || task.status == TaskStatus::Archived {
                continue;
            }
            // If this task was moved from another mapped project and this target project
            // happens to sync before the source project, remove the stale reminder from
            // the previous list before replacing the task link.
            if let Ok(Some(old_link)) = hub_service.store.get_reminders_task_link_by_task(&task.id) {
                if old_link.reminder_list_id != mapping.reminder_list_id {
                    let _ = self
                        .backend
                        .delete_reminder(&old_link.reminder_id, &old_link.reminder_list_id);
                    let _ = hub_service.store.delete_reminders_task_link(&task.id);
                }
            }
            let tether_done = task.status == TaskStatus::Done;
            let draft = ReminderItem {
                id: String::new(),
                local_id: None,
                list_id: mapping.reminder_list_id.clone(),
                title: task.title.clone(),
                notes: task.description.clone(),
                completed: tether_done,
                priority: tether_priority_to_ek(task.priority),
                due_at: task.due_at.map(TetherTime::format_iso8601),
                modified_at: None,
            };
            let saved = self.backend.upsert_reminder(&draft)?;
            linked_task_ids.insert(task.id.clone());
            linked_rem_ids.insert(saved.id.clone());
            let link = RemindersTaskLink {
                task_id: task.id.clone(),
                reminder_id: saved.id,
                reminder_list_id: mapping.reminder_list_id.clone(),
                last_tether_done: tether_done,
                last_reminder_completed: saved.completed,
                last_synced_title: task.title.clone(),
                last_synced_at: now_iso.clone(),
            };
            let _ = hub_service.store.upsert_reminders_task_link(&link);
            result.pushed_to_reminders += 1;
        }

        // 3. Pull unlinked Apple Reminders -> Tether tasks in this project
        for rem in &reminders {
            if linked_rem_ids.contains(&rem.id) || rem.title.trim().is_empty() {
                continue;
            }
            // Skip already-completed historical reminders on first pull so we don't flood Tether
            if rem.completed {
                continue;
            }
            let due_at = rem.due_at.as_deref().and_then(TetherTime::parse_iso8601);
            let created = hub_service
                .create_task(
                    None,
                    Some(mapping.project_id.clone()),
                    rem.title.trim().to_string(),
                    rem.notes.clone(),
                    ek_priority_to_tether(rem.priority),
                    Vec::new(),
                    due_at,
                    Vec::new(),
                    PostActions::default(),
                )
                .map_err(|e| e.to_string())?;

            let link = RemindersTaskLink {
                task_id: created.id,
                reminder_id: rem.id.clone(),
                reminder_list_id: mapping.reminder_list_id.clone(),
                last_tether_done: false,
                last_reminder_completed: false,
                last_synced_title: created.title,
                last_synced_at: now_iso.clone(),
            };
            let _ = hub_service.store.upsert_reminders_task_link(&link);
            result.pulled_from_reminders += 1;
        }

        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct MockRemindersBackend {
    pub auth: Mutex<RemindersAuthStatus>,
    pub lists: Mutex<Vec<ReminderListInfo>>,
    pub reminders: Mutex<Vec<ReminderItem>>,
}

impl MockRemindersBackend {
    pub fn authorized(lists: Vec<ReminderListInfo>, reminders: Vec<ReminderItem>) -> Self {
        Self {
            auth: Mutex::new(RemindersAuthStatus::Authorized),
            lists: Mutex::new(lists),
            reminders: Mutex::new(reminders),
        }
    }
}

impl RemindersBackend for MockRemindersBackend {
    fn auth_status(&self) -> RemindersAuthStatus {
        *self.auth.lock().unwrap()
    }
    fn request_access(&self) -> RemindersAuthStatus {
        *self.auth.lock().unwrap() = RemindersAuthStatus::Authorized;
        RemindersAuthStatus::Authorized
    }
    fn list_lists(&self) -> Result<Vec<ReminderListInfo>, String> {
        Ok(self.lists.lock().unwrap().clone())
    }
    fn create_list(&self, title: &str) -> Result<ReminderListInfo, String> {
        let info = ReminderListInfo {
            id: format!("rem-list-{}", uuid::Uuid::new_v4()),
            title: title.to_string(),
            color: "#5b7fa6".to_string(),
        };
        self.lists.lock().unwrap().push(info.clone());
        Ok(info)
    }
    fn fetch_reminders(&self, list_id: &str) -> Result<Vec<ReminderItem>, String> {
        Ok(self
            .reminders
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.list_id == list_id)
            .cloned()
            .collect())
    }
    fn upsert_reminder(&self, item: &ReminderItem) -> Result<ReminderItem, String> {
        let mut guard = self.reminders.lock().unwrap();
        let mut saved = item.clone();
        if saved.id.is_empty() {
            saved.id = format!("rem-{}", uuid::Uuid::new_v4());
        }
        saved.modified_at = Some(TetherTime::format_iso8601(TetherTime::now()));
        if let Some(slot) = guard.iter_mut().find(|r| r.id == saved.id) {
            *slot = saved.clone();
        } else {
            guard.push(saved.clone());
        }
        Ok(saved)
    }
    fn delete_reminder(&self, reminder_id: &str, _list_id: &str) -> Result<bool, String> {
        let mut guard = self.reminders.lock().unwrap();
        let before = guard.len();
        guard.retain(|r| r.id != reminder_id);
        Ok(guard.len() < before)
    }
}
