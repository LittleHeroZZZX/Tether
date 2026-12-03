use crate::domain::*;
use crate::handoff::resolver::HandoffEnvironment;
use crate::handoff::url_extractor::UrlExtractor;
use async_trait::async_trait;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationPayload {
    pub identifier: String,
    pub category_identifier: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
    pub mode: NotifyMode,
    pub sound: bool,
    pub trigger: HandoffTrigger,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub primary_url: Option<String>,
    pub click_to_open_urls: Vec<String>,
}

impl NotificationPayload {
    pub const DEFAULT_CATEGORY_IDENTIFIER: &'static str = "TETHER_HANDOFF";
}

#[async_trait]
pub trait NotificationDispatcher: Send + Sync {
    async fn request_authorization_if_needed(&self) -> bool;
    async fn dispatch(&self, payload: NotificationPayload);
}

#[async_trait]
pub trait UrlOpener: Send + Sync {
    async fn open(&self, url: &str) -> bool;
}

#[async_trait]
pub trait SessionFocuser: Send + Sync {
    async fn focus(&self, session: &AgentSession, target: Option<&WorkspaceTarget>) -> bool;
}

#[async_trait]
pub trait EnvironmentMonitor: Send + Sync {
    async fn current_environment(&self, session: Option<&AgentSession>) -> HandoffEnvironment;
}

// MARK: - Noop / Test Doubles

#[derive(Debug, Default)]
pub struct NoopNotificationDispatcher;

#[async_trait]
impl NotificationDispatcher for NoopNotificationDispatcher {
    async fn request_authorization_if_needed(&self) -> bool {
        false
    }
    async fn dispatch(&self, _payload: NotificationPayload) {}
}

#[derive(Debug, Default)]
pub struct NoopUrlOpener;

#[async_trait]
impl UrlOpener for NoopUrlOpener {
    async fn open(&self, _url: &str) -> bool {
        false
    }
}

#[derive(Debug, Default)]
pub struct NoopSessionFocuser;

#[async_trait]
impl SessionFocuser for NoopSessionFocuser {
    async fn focus(&self, _session: &AgentSession, _target: Option<&WorkspaceTarget>) -> bool {
        false
    }
}

#[derive(Debug, Default, Clone)]
pub struct FixedEnvironmentMonitor {
    pub environment: HandoffEnvironment,
}

impl FixedEnvironmentMonitor {
    pub fn new(environment: HandoffEnvironment) -> Self {
        Self { environment }
    }
}

#[async_trait]
impl EnvironmentMonitor for FixedEnvironmentMonitor {
    async fn current_environment(&self, _session: Option<&AgentSession>) -> HandoffEnvironment {
        self.environment
    }
}

#[derive(Debug, Default)]
pub struct InMemoryNotificationDispatcher {
    pub dispatched: Mutex<Vec<NotificationPayload>>,
    pub auth_requests: Mutex<usize>,
    pub authorization_granted: bool,
}

impl InMemoryNotificationDispatcher {
    pub fn new(authorization_granted: bool) -> Self {
        Self {
            dispatched: Mutex::new(Vec::new()),
            auth_requests: Mutex::new(0),
            authorization_granted,
        }
    }

    pub fn take_dispatched(&self) -> Vec<NotificationPayload> {
        self.dispatched.lock().unwrap().clone()
    }
}

#[async_trait]
impl NotificationDispatcher for InMemoryNotificationDispatcher {
    async fn request_authorization_if_needed(&self) -> bool {
        *self.auth_requests.lock().unwrap() += 1;
        self.authorization_granted
    }

    async fn dispatch(&self, payload: NotificationPayload) {
        self.dispatched.lock().unwrap().push(payload);
    }
}

#[derive(Debug)]
pub struct RecordingUrlOpener {
    pub opened_urls: Mutex<Vec<String>>,
    pub return_value: bool,
}

impl RecordingUrlOpener {
    pub fn new(return_value: bool) -> Self {
        Self {
            opened_urls: Mutex::new(Vec::new()),
            return_value,
        }
    }

    pub fn recorded(&self) -> Vec<String> {
        self.opened_urls.lock().unwrap().clone()
    }
}

#[async_trait]
impl UrlOpener for RecordingUrlOpener {
    async fn open(&self, url: &str) -> bool {
        self.opened_urls.lock().unwrap().push(url.to_string());
        self.return_value
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedFocusCall {
    pub session_id: String,
    pub target_id: Option<String>,
}

#[derive(Debug)]
pub struct RecordingSessionFocuser {
    pub calls: Mutex<Vec<RecordedFocusCall>>,
    pub return_value: bool,
}

impl RecordingSessionFocuser {
    pub fn new(return_value: bool) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            return_value,
        }
    }

    pub fn recorded(&self) -> Vec<RecordedFocusCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl SessionFocuser for RecordingSessionFocuser {
    async fn focus(&self, session: &AgentSession, target: Option<&WorkspaceTarget>) -> bool {
        self.calls.lock().unwrap().push(RecordedFocusCall {
            session_id: session.id.clone(),
            target_id: target.map(|t| t.id.clone()),
        });
        self.return_value
    }
}

// MARK: - macOS Production Implementations

#[derive(Debug, Default)]
pub struct WorkspaceUrlOpener;

#[async_trait]
impl UrlOpener for WorkspaceUrlOpener {
    async fn open(&self, url: &str) -> bool {
        if UrlExtractor::validate_explicit_url(url).is_none() {
            return false;
        }
        if TestActivationGuard::is_suppressed() {
            return true;
        }
        open_url_via_os(url).await
    }
}

#[derive(Debug, Default)]
pub struct DeepLinkUrlOpener;

impl DeepLinkUrlOpener {
    const ALLOWED_SCHEMES: &'static [&'static str] = &["antigravity", "codex", "http", "https"];
}

#[async_trait]
impl UrlOpener for DeepLinkUrlOpener {
    async fn open(&self, url: &str) -> bool {
        let Some(scheme_sep) = url.find("://") else {
            return false;
        };
        let scheme = url[..scheme_sep].to_ascii_lowercase();
        if !Self::ALLOWED_SCHEMES.contains(&scheme.as_str()) {
            return false;
        }
        if (scheme == "http" || scheme == "https")
            && UrlExtractor::validate_explicit_url(url).is_none()
        {
            return false;
        }
        if TestActivationGuard::is_suppressed() {
            return true;
        }
        open_url_via_os(url).await
    }
}

pub async fn open_url_via_os(url: &str) -> bool {
    let url = url.to_string();
    #[cfg(target_os = "macos")]
    {
        tokio::process::Command::new("/usr/bin/open")
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        tokio::task::spawn_blocking(move || open_url_windows(&url))
            .await
            .unwrap_or(false)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        tokio::process::Command::new("xdg-open")
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

#[cfg(windows)]
pub fn open_url_windows(target: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let op: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
    let file: Vec<u16> = OsStr::new(target).encode_wide().chain(Some(0)).collect();
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    (rc as isize) > 32
}

#[cfg(target_os = "macos")]
mod macos_un_ffi {
    use std::ffi::{CStr, CString};
    use std::os::raw::{c_char, c_int};
    use std::sync::{Arc, OnceLock};

    pub type NotificationClickHandler = Arc<dyn Fn(Option<String>, Option<String>) + Send + Sync>;

    static CLICK_HANDLER: OnceLock<std::sync::Mutex<Option<NotificationClickHandler>>> =
        OnceLock::new();

    extern "C" {
        fn tether_un_init(click_cb: Option<extern "C" fn(*const c_char, *const c_char)>);
        fn tether_un_auth_status() -> *mut c_char;
        fn tether_un_request_auth() -> *mut c_char;
        fn tether_un_deliver(
            identifier: *const c_char,
            title: *const c_char,
            subtitle: *const c_char,
            body: *const c_char,
            sound: c_int,
            task_id: *const c_char,
            session_id: *const c_char,
        ) -> *mut c_char;
        fn tether_un_free_string(ptr: *mut c_char);
    }

    extern "C" fn click_trampoline(task_id: *const c_char, session_id: *const c_char) {
        let tid = if task_id.is_null() {
            None
        } else {
            let s = unsafe { CStr::from_ptr(task_id) }
                .to_string_lossy()
                .trim()
                .to_string();
            (!s.is_empty()).then_some(s)
        };
        let sid = if session_id.is_null() {
            None
        } else {
            let s = unsafe { CStr::from_ptr(session_id) }
                .to_string_lossy()
                .trim()
                .to_string();
            (!s.is_empty()).then_some(s)
        };
        if let Some(lock) = CLICK_HANDLER.get() {
            if let Some(cb) = lock.lock().unwrap().clone() {
                cb(tid, sid);
            }
        }
    }

    fn take_owned(ptr: *mut c_char) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
        unsafe { tether_un_free_string(ptr) };
        Some(s)
    }

    pub fn init(handler: Option<NotificationClickHandler>) {
        let cell = CLICK_HANDLER.get_or_init(|| std::sync::Mutex::new(None));
        *cell.lock().unwrap() = handler;
        unsafe {
            tether_un_init(Some(click_trampoline));
        }
    }

    pub fn auth_status() -> String {
        take_owned(unsafe { tether_un_auth_status() }).unwrap_or_else(|| "unsupported".to_string())
    }

    pub fn request_auth() -> String {
        take_owned(unsafe { tether_un_request_auth() }).unwrap_or_else(|| "unsupported".to_string())
    }

    pub fn deliver(
        identifier: &str,
        title: &str,
        subtitle: Option<&str>,
        body: &str,
        sound: bool,
        task_id: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<(), String> {
        let clean = |s: &str| s.replace('\0', " ");
        let c_id = CString::new(clean(identifier)).unwrap_or_default();
        let c_title = CString::new(clean(title)).unwrap_or_default();
        let c_sub = CString::new(clean(subtitle.unwrap_or(""))).unwrap_or_default();
        let c_body = CString::new(clean(body)).unwrap_or_default();
        let c_tid = CString::new(clean(task_id.unwrap_or(""))).unwrap_or_default();
        let c_sid = CString::new(clean(session_id.unwrap_or(""))).unwrap_or_default();

        let err_ptr = unsafe {
            tether_un_deliver(
                c_id.as_ptr(),
                c_title.as_ptr(),
                c_sub.as_ptr(),
                c_body.as_ptr(),
                if sound { 1 } else { 0 },
                c_tid.as_ptr(),
                c_sid.as_ptr(),
            )
        };
        match take_owned(err_ptr) {
            Some(err) if !err.trim().is_empty() => Err(err),
            _ => Ok(()),
        }
    }
}

#[cfg(windows)]
mod windows_toast {
    use super::NotificationPayload;
    use std::sync::{Arc, Mutex, OnceLock};
    use tauri_winrt_notification::{Sound, Toast};

    pub type NotificationClickHandler = Arc<dyn Fn(Option<String>, Option<String>) + Send + Sync>;

    static CLICK_HANDLER: OnceLock<Mutex<Option<NotificationClickHandler>>> = OnceLock::new();

    pub fn init(handler: Option<NotificationClickHandler>) {
        let cell = CLICK_HANDLER.get_or_init(|| Mutex::new(None));
        *cell.lock().unwrap() = handler;
    }

    pub fn deliver(payload: &NotificationPayload) -> Result<(), String> {
        let click_cb = CLICK_HANDLER
            .get()
            .and_then(|cell| cell.lock().ok().and_then(|g| g.clone()));
        let task_id = payload.task_id.clone();
        let session_id = payload.session_id.clone();

        let build_toast = |app_id: &str| {
            let mut toast = Toast::new(app_id).title(&payload.title);
            if let Some(sub) = payload
                .subtitle
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                toast = toast.text1(sub).text2(&payload.body);
            } else {
                toast = toast.text1(&payload.body);
            }
            if payload.sound {
                toast = toast.sound(Some(Sound::Default));
            } else {
                toast = toast.sound(None);
            }
            if let Some(cb) = click_cb.clone() {
                let tid = task_id.clone();
                let sid = session_id.clone();
                toast = toast.on_activated(move |_action| {
                    cb(tid.clone(), sid.clone());
                    Ok(())
                });
            }
            toast
        };

        // Prefer the registered Tether AUMID (`com.tether.app` created by the NSIS installer),
        // falling back to PowerShell's registered AUMID for unpackaged local dev builds.
        if build_toast("com.tether.app").show().is_ok() {
            return Ok(());
        }
        build_toast(Toast::POWERSHELL_APP_ID)
            .show()
            .map_err(|e| format!("Windows Toast delivery failed: {e}"))
    }
}

pub fn macos_notifications_init(
    on_click: Option<std::sync::Arc<dyn Fn(Option<String>, Option<String>) + Send + Sync>>,
) {
    #[cfg(target_os = "macos")]
    macos_un_ffi::init(on_click);
    #[cfg(windows)]
    windows_toast::init(on_click);
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    let _ = on_click;
}

pub fn macos_notifications_auth_status() -> String {
    #[cfg(target_os = "macos")]
    {
        if !MacOsNotificationDispatcher::is_bundled_app_process() {
            return "unsupported".to_string();
        }
        macos_un_ffi::auth_status()
    }
    #[cfg(windows)]
    {
        "authorized".to_string()
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        "unsupported".to_string()
    }
}

pub fn macos_notifications_request_auth() -> String {
    #[cfg(target_os = "macos")]
    {
        if !MacOsNotificationDispatcher::is_bundled_app_process() {
            return "unsupported".to_string();
        }
        macos_un_ffi::request_auth()
    }
    #[cfg(windows)]
    {
        "authorized".to_string()
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        "unsupported".to_string()
    }
}

pub fn macos_notifications_deliver(payload: &NotificationPayload) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if !MacOsNotificationDispatcher::is_bundled_app_process() {
            return Err("Notifications require running Tether.app".to_string());
        }
        macos_un_ffi::deliver(
            &payload.identifier,
            &payload.title,
            payload.subtitle.as_deref(),
            &payload.body,
            payload.sound,
            payload.task_id.as_deref(),
            payload.session_id.as_deref(),
        )
    }
    #[cfg(windows)]
    {
        windows_toast::deliver(payload)
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        let _ = payload;
        Err("Unsupported platform".to_string())
    }
}

#[derive(Debug, Default)]
pub struct MacOsNotificationDispatcher;

impl MacOsNotificationDispatcher {
    pub fn is_bundled_app_process() -> bool {
        #[cfg(target_os = "macos")]
        {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.to_str().map(|s| s.contains(".app/Contents/MacOS/")))
                .unwrap_or(false)
        }
        #[cfg(windows)]
        {
            true
        }
        #[cfg(all(not(target_os = "macos"), not(windows)))]
        {
            false
        }
    }
}

#[async_trait]
impl NotificationDispatcher for MacOsNotificationDispatcher {
    async fn request_authorization_if_needed(&self) -> bool {
        if TestActivationGuard::is_suppressed() || !Self::is_bundled_app_process() {
            return false;
        }
        tokio::task::spawn_blocking(|| {
            let status = macos_notifications_auth_status();
            if status == "not_determined" {
                let next = macos_notifications_request_auth();
                next == "authorized" || next == "provisional"
            } else {
                status == "authorized" || status == "provisional"
            }
        })
        .await
        .unwrap_or(false)
    }

    async fn dispatch(&self, payload: NotificationPayload) {
        if TestActivationGuard::is_suppressed()
            || !Self::is_bundled_app_process()
            || payload.mode == NotifyMode::Silent
        {
            return;
        }
        let _ = tokio::task::spawn_blocking(move || {
            let status = macos_notifications_auth_status();
            if status == "not_determined" {
                let _ = macos_notifications_request_auth();
            }
            if let Err(err) = macos_notifications_deliver(&payload) {
                eprintln!("[Tether] UNUserNotificationCenter deliver failed: {err}");
            }
        })
        .await;
    }
}

#[derive(Debug, Default)]
pub struct MacOsEnvironmentMonitor;

impl MacOsEnvironmentMonitor {
    fn is_focus_mode_active() -> bool {
        #[cfg(target_os = "macos")]
        {
            let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
                return false;
            };
            let path = home.join("Library/DoNotDisturb/DB/Assertions.json");
            let Ok(data) = std::fs::read(&path) else {
                return false;
            };
            let Ok(json) = serde_json::from_slice::<serde_json::Value>(&data) else {
                return false;
            };
            let Some(entries) = json.get("data").and_then(|v| v.as_array()) else {
                return false;
            };
            for entry in entries {
                if entry
                    .get("storeAssertionRecords")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| !arr.is_empty())
                {
                    return true;
                }
            }
            false
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Shell::{
                SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_QUIET_TIME,
                QUNS_RUNNING_D3D_FULL_SCREEN,
            };
            let mut state = 0i32;
            let hr = unsafe { SHQueryUserNotificationState(&mut state) };
            if hr != 0 {
                return false;
            }
            matches!(
                state,
                QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE | QUNS_QUIET_TIME
            )
        }
        #[cfg(all(not(target_os = "macos"), not(windows)))]
        {
            false
        }
    }
}

#[async_trait]
impl EnvironmentMonitor for MacOsEnvironmentMonitor {
    async fn current_environment(&self, session: Option<&AgentSession>) -> HandoffEnvironment {
        let is_dnd = Self::is_focus_mode_active();
        let is_frontmost = match session {
            Some(sess) => crate::adapters::window_focuser::is_agent_app_frontmost(sess.agent_type),
            None => false,
        };
        HandoffEnvironment {
            is_dnd_active: is_dnd,
            is_target_app_frontmost: is_frontmost,
        }
    }
}
