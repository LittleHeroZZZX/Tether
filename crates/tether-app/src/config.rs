use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use tether_core::adapters::default_tether_data_dir;
use tether_core::domain::TestActivationGuard;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    pub is_headless: bool,
    pub db_path: Option<String>,
    pub socket_path: Option<String>,
}

impl LaunchOptions {
    pub fn parse_env_and_args() -> Self {
        let args: Vec<String> = std::env::args().collect();
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::parse(&args, &env)
    }

    pub fn parse(arguments: &[String], environment: &HashMap<String, String>) -> Self {
        let mut is_headless = environment
            .get("TETHER_HEADLESS")
            .map(|s| s.trim().to_ascii_lowercase())
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));

        let mut db_path: Option<String> = None;
        let mut socket_path: Option<String> = None;

        let mut idx = 1usize;
        while idx < arguments.len() {
            let arg = &arguments[idx];
            match arg.as_str() {
                "--headless" => is_headless = true,
                "--db" => {
                    if idx + 1 < arguments.len() {
                        db_path = Some(arguments[idx + 1].clone());
                        idx += 1;
                    }
                }
                "--socket" => {
                    if idx + 1 < arguments.len() {
                        socket_path = Some(arguments[idx + 1].clone());
                        idx += 1;
                    }
                }
                _ => {
                    if let Some(v) = arg.strip_prefix("--db=") {
                        db_path = Some(v.to_string());
                    } else if let Some(v) = arg.strip_prefix("--socket=") {
                        socket_path = Some(v.to_string());
                    }
                }
            }
            idx += 1;
        }

        Self {
            is_headless,
            db_path,
            socket_path,
        }
    }

    pub fn suppresses_activation(environment: &HashMap<String, String>) -> bool {
        if TestActivationGuard::is_suppressed_in_env(environment) {
            return true;
        }
        environment
            .get("TETHER_E2E_BACKGROUND")
            .map(|s| s.trim().to_ascii_lowercase())
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppLanguage {
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-Hans")]
    ZhHans,
}

impl AppLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhHans => "zh-Hans",
        }
    }

    pub fn parse(raw: Option<&str>) -> Option<Self> {
        let trimmed = raw?.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("zh") {
            return Some(Self::ZhHans);
        }
        if lower.starts_with("en") {
            return Some(Self::En);
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppAppearance {
    System,
    Light,
    Dark,
}

impl AppAppearance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw?.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub fn effective_theme(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => {
                #[cfg(target_os = "macos")]
                {
                    // Detect macOS system dark mode via `defaults read -g AppleInterfaceStyle`
                    let is_dark = std::process::Command::new("/usr/bin/defaults")
                        .args(["read", "-g", "AppleInterfaceStyle"])
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| {
                            String::from_utf8_lossy(&o.stdout)
                                .trim()
                                .eq_ignore_ascii_case("Dark")
                        })
                        .unwrap_or(true);
                    if is_dark { "dark" } else { "light" }
                }
                #[cfg(windows)]
                {
                    if detect_windows_dark_theme() {
                        "dark"
                    } else {
                        "light"
                    }
                }
                #[cfg(all(not(target_os = "macos"), not(windows)))]
                {
                    "dark"
                }
            }
        }
    }
}

#[cfg(windows)]
fn detect_windows_dark_theme() -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
    };

    let subkey: Vec<u16> = OsStr::new(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
    )
    .encode_wide()
    .chain(Some(0))
    .collect();
    let value_name: Vec<u16> = OsStr::new("AppsUseLightTheme")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut data: u32 = 0;
    let mut data_size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut core::ffi::c_void,
            &mut data_size,
        )
    };
    if status == 0 {
        // AppsUseLightTheme == 0 means Dark Mode, 1 means Light Mode
        data == 0
    } else {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutConfig {
    #[serde(default = "ShortcutConfig::default_quick_add")]
    pub quick_add: String,
    #[serde(default = "ShortcutConfig::default_show_app")]
    pub show_app: String,
    #[serde(default = "ShortcutConfig::default_new_task")]
    pub new_task: String,
    #[serde(default = "ShortcutConfig::default_search")]
    pub search: String,
}

impl ShortcutConfig {
    pub fn default_quick_add() -> String {
        #[cfg(target_os = "macos")]
        {
            "Super+Shift+Space".to_string()
        }
        #[cfg(not(target_os = "macos"))]
        {
            "Alt+Shift+Space".to_string()
        }
    }

    pub fn default_show_app() -> String {
        "Alt+Shift+KeyT".to_string()
    }

    pub fn default_new_task() -> String {
        #[cfg(target_os = "macos")]
        {
            "Super+KeyN".to_string()
        }
        #[cfg(not(target_os = "macos"))]
        {
            "Control+KeyN".to_string()
        }
    }

    pub fn default_search() -> String {
        #[cfg(target_os = "macos")]
        {
            "Super+KeyF".to_string()
        }
        #[cfg(not(target_os = "macos"))]
        {
            "Control+KeyF".to_string()
        }
    }

    pub fn platform_default() -> Self {
        Self {
            quick_add: Self::default_quick_add(),
            show_app: Self::default_show_app(),
            new_task: Self::default_new_task(),
            search: Self::default_search(),
        }
    }

    pub fn normalized(&self) -> Self {
        Self {
            quick_add: self.quick_add.trim().to_string(),
            show_app: self.show_app.trim().to_string(),
            new_task: self.new_task.trim().to_string(),
            search: self.search.trim().to_string(),
        }
    }
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self::platform_default()
    }
}

pub struct PreferencesStore {
    path: PathBuf,
}

impl PreferencesStore {
    pub const KEY_LANGUAGE: &'static str = "tether.language";
    pub const KEY_APPEARANCE: &'static str = "tether.appearance";
    pub const KEY_ONBOARDING_COMPLETED: &'static str = "tether.onboarding_completed";
    pub const KEY_SHORTCUTS: &'static str = "tether.shortcuts";

    pub fn from_env(env: &HashMap<String, String>) -> Self {
        let path = if let Some(tether_home) = env.get("TETHER_HOME").filter(|s| !s.trim().is_empty()) {
            #[cfg(target_os = "macos")]
            {
                PathBuf::from(tether_home).join("Library/Application Support/Tether/preferences.json")
            }
            #[cfg(not(target_os = "macos"))]
            {
                PathBuf::from(tether_home).join("preferences.json")
            }
        } else {
            default_tether_data_dir(env).join("preferences.json")
        };
        Self { path }
    }

    pub fn read_string(&self, key: &str) -> Option<String> {
        let data = fs::read(&self.path).ok()?;
        let map: HashMap<String, String> = serde_json::from_slice(&data).ok()?;
        map.get(key).cloned()
    }

    pub fn write_string(&self, key: &str, value: &str) {
        let mut map: HashMap<String, String> = fs::read(&self.path)
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        map.insert(key.to_string(), value.to_string());
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&map) {
            let _ = fs::write(&self.path, bytes);
        }
    }

    pub fn resolve_initial_language(&self, env: &HashMap<String, String>) -> AppLanguage {
        if let Some(l) = AppLanguage::parse(env.get("TETHER_LANG").map(String::as_str)) {
            return l;
        }
        if let Some(l) = AppLanguage::parse(self.read_string(Self::KEY_LANGUAGE).as_deref()) {
            return l;
        }
        if let Some(l) = AppLanguage::parse(env.get("TETHER_DEFAULT_LANG").map(String::as_str)) {
            return l;
        }
        if env.get("TETHER_E2E_ISOLATED").map(String::as_str) == Some("1") {
            return AppLanguage::En;
        }
        if let Some(lang_env) = env.get("LANG").map(String::as_str) {
            if let Some(l) = AppLanguage::parse(Some(lang_env)) {
                return l;
            }
        }
        AppLanguage::En
    }

    pub fn resolve_initial_appearance(&self, env: &HashMap<String, String>) -> AppAppearance {
        if let Some(a) = AppAppearance::parse(env.get("TETHER_APPEARANCE").map(String::as_str)) {
            return a;
        }
        if let Some(a) = AppAppearance::parse(self.read_string(Self::KEY_APPEARANCE).as_deref()) {
            return a;
        }
        AppAppearance::System
    }

    pub fn resolve_onboarding_completed(&self, env: &HashMap<String, String>) -> bool {
        if env.get("TETHER_E2E_ISOLATED").map(String::as_str) == Some("1") {
            return true;
        }
        self.read_string(Self::KEY_ONBOARDING_COMPLETED)
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    }

    pub fn resolve_shortcuts(&self) -> ShortcutConfig {
        self.read_string(Self::KEY_SHORTCUTS)
            .and_then(|raw| serde_json::from_str::<ShortcutConfig>(&raw).ok())
            .map(|sc| sc.normalized())
            .unwrap_or_else(ShortcutConfig::platform_default)
    }

    pub fn write_shortcuts(&self, shortcuts: &ShortcutConfig) {
        if let Ok(raw) = serde_json::to_string(&shortcuts.normalized()) {
            self.write_string(Self::KEY_SHORTCUTS, &raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_options_parsing_and_activation_guard() {
        let empty = HashMap::new();
        assert!(!LaunchOptions::suppresses_activation(&empty));

        let mut env = HashMap::new();
        env.insert("TETHER_TEST_NO_ACTIVATE".to_string(), "1".to_string());
        assert!(LaunchOptions::suppresses_activation(&env));

        let mut bg_env = HashMap::new();
        bg_env.insert("TETHER_E2E_BACKGROUND".to_string(), "1".to_string());
        assert!(LaunchOptions::suppresses_activation(&bg_env));

        let args: Vec<String> = [
            "Tether",
            "--headless",
            "--db",
            "/tmp/a.sqlite",
            "--socket=/tmp/a.sock",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let opts = LaunchOptions::parse(&args, &empty);
        assert!(opts.is_headless);
        assert_eq!(opts.db_path.as_deref(), Some("/tmp/a.sqlite"));
        assert_eq!(opts.socket_path.as_deref(), Some("/tmp/a.sock"));
    }

    #[test]
    fn shortcuts_persistence_and_defaults() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut env = HashMap::new();
        env.insert(
            "TETHER_HOME".to_string(),
            dir.path().to_string_lossy().to_string(),
        );
        let store = PreferencesStore::from_env(&env);
        let defaults = store.resolve_shortcuts();
        assert_eq!(defaults, ShortcutConfig::platform_default());

        let custom = ShortcutConfig {
            quick_add: "Alt+Shift+KeyQ".to_string(),
            show_app: "Super+Shift+KeyT".to_string(),
            new_task: "Super+KeyK".to_string(),
            search: "".to_string(),
        };
        store.write_shortcuts(&custom);
        assert_eq!(store.resolve_shortcuts(), custom);
    }
}
