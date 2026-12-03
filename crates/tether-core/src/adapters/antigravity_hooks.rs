use crate::adapters::codex_hooks::CodexHooksInstaller;
use crate::adapters::types::{atomic_replace_file, expand_tilde, home_directory};
use crate::domain::{format_backup_timestamp, new_uuid, TetherTime, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AntigravityHooksInstallerError {
    #[error("Invalid Antigravity hooks JSON: {0}")]
    InvalidJson(String),
    #[error("Invalid Antigravity hooks structure: {0}")]
    InvalidHooksStructure(String),
    #[error("Antigravity hooks I/O failure: {0}")]
    IoFailure(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntigravityHooksInstallResult {
    pub hooks_path: String,
    pub backup_path: Option<String>,
    pub events_updated: Vec<String>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntigravityHooksStatus {
    pub hooks_path: String,
    pub file_exists: bool,
    pub installed_events: Vec<String>,
    pub missing_events: Vec<String>,
    pub is_fully_installed: bool,
    #[serde(default)]
    pub mcp_config_path: String,
    #[serde(default)]
    pub mcp_installed: bool,
    pub error_message: Option<String>,
}

pub struct AntigravityHooksInstaller;

impl AntigravityHooksInstaller {
    pub const MANAGED_HOOK_NAME: &'static str = "tether-sync";
    pub const MANAGED_EVENTS: &'static [&'static str] = &["SessionStart", "PreInvocation", "Stop"];

    pub fn default_hooks_path(env: &HashMap<String, String>) -> PathBuf {
        if let Some(custom) = env
            .get("TETHER_ANTIGRAVITY_HOOKS_PATH")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(expand_tilde(custom, env));
        }
        home_directory(env).join(".gemini/config/hooks.json")
    }

    pub fn default_mcp_config_path(env: &HashMap<String, String>) -> PathBuf {
        if let Some(custom) = env
            .get("TETHER_ANTIGRAVITY_MCP_CONFIG_PATH")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(expand_tilde(custom, env));
        }
        home_directory(env).join(".gemini/config/mcp_config.json")
    }

    pub fn inspect_mcp_installed(
        mcp_path: Option<&str>,
        tether_binary_path: Option<&str>,
        env: &HashMap<String, String>,
    ) -> (String, bool) {
        let target = match mcp_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(expand_tilde(p, env)),
            None => Self::default_mcp_config_path(env),
        };
        let target_str = target.to_string_lossy().to_string();
        let Ok(data) = fs::read(&target) else {
            return (target_str, false);
        };
        let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(&data) else {
            return (target_str, false);
        };
        let bin_path = tether_binary_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(CodexHooksInstaller::default_tether_binary_path);
        let installed = root
            .get("mcpServers")
            .and_then(Value::as_object)
            .and_then(|servers| servers.get("tether"))
            .and_then(Value::as_object)
            .is_some_and(|entry| {
                let cmd_ok = entry
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c == bin_path);
                let args_ok = entry
                    .get("args")
                    .and_then(Value::as_array)
                    .is_some_and(|a| a.len() == 1 && a[0].as_str() == Some("mcp"));
                cmd_ok && args_ok
            });
        (target_str, installed)
    }

    pub fn install_mcp_with_env(
        mcp_path: Option<&str>,
        tether_binary_path: Option<&str>,
        env: &HashMap<String, String>,
        now: Timestamp,
    ) -> Result<bool, AntigravityHooksInstallerError> {
        let target = match mcp_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(expand_tilde(p, env)),
            None => Self::default_mcp_config_path(env),
        };
        let target_str = target.to_string_lossy().to_string();
        let bin_path = tether_binary_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(CodexHooksInstaller::default_tether_binary_path);

        let existed = target.exists();
        let existing_bytes = if existed {
            fs::read(&target)
                .map_err(|e| AntigravityHooksInstallerError::IoFailure(e.to_string()))?
        } else {
            Vec::new()
        };

        let mut root_obj: Map<String, Value> = if existing_bytes.is_empty()
            || std::str::from_utf8(&existing_bytes).is_ok_and(|s| s.trim().is_empty())
        {
            Map::new()
        } else {
            match serde_json::from_slice::<Value>(&existing_bytes) {
                Ok(Value::Object(m)) => m,
                Ok(_) => {
                    return Err(AntigravityHooksInstallerError::InvalidHooksStructure(
                        "Top-level Antigravity mcp_config.json must be a JSON object".to_string(),
                    ))
                }
                Err(e) => return Err(AntigravityHooksInstallerError::InvalidJson(e.to_string())),
            }
        };

        let desired = json!({
            "command": bin_path,
            "args": ["mcp"]
        });

        let servers = root_obj
            .entry("mcpServers".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(servers_obj) = servers.as_object_mut() else {
            return Err(AntigravityHooksInstallerError::InvalidHooksStructure(
                "mcpServers in mcp_config.json must be a JSON object".to_string(),
            ));
        };

        if existed && servers_obj.get("tether") == Some(&desired) {
            return Ok(false);
        }
        servers_obj.insert("tether".to_string(), desired);

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| AntigravityHooksInstallerError::IoFailure(e.to_string()))?;
        }
        if existed && !existing_bytes.is_empty() {
            let stamp = format_backup_timestamp(now);
            let bk = PathBuf::from(format!("{target_str}.bak.{stamp}"));
            let _ = fs::write(&bk, &existing_bytes);
        }

        let serialized = serde_json::to_string_pretty(&Value::Object(root_obj))
            .map_err(|e| AntigravityHooksInstallerError::InvalidJson(e.to_string()))?
            + "\n";
        atomic_write(&target, serialized.as_bytes())?;
        Ok(true)
    }

    pub fn expected_command(tether_binary_path: &str, event_name: &str) -> String {
        format!(
            "{} hook --agent antigravity --event {}",
            CodexHooksInstaller::shell_quoted(tether_binary_path),
            event_name
        )
    }

    pub fn inspect_status(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> AntigravityHooksStatus {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::inspect_status_with_env(hooks_path, tether_binary_path, &env)
    }

    pub fn inspect_status_with_env(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        env: &HashMap<String, String>,
    ) -> AntigravityHooksStatus {
        let all_events: Vec<String> = Self::MANAGED_EVENTS
            .iter()
            .map(|e| (*e).to_string())
            .collect();

        let target = match hooks_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(expand_tilde(p, env)),
            None => Self::default_hooks_path(env),
        };
        let target_str = target.to_string_lossy().to_string();
        let sibling_mcp = hooks_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|_| target.parent().map(|p| p.join("mcp_config.json").to_string_lossy().to_string()));
        let (mcp_config_path, mcp_installed) =
            Self::inspect_mcp_installed(sibling_mcp.as_deref(), tether_binary_path, env);

        if !target.exists() {
            return AntigravityHooksStatus {
                hooks_path: target_str,
                file_exists: false,
                installed_events: Vec::new(),
                missing_events: all_events,
                is_fully_installed: false,
                mcp_config_path,
                mcp_installed,
                error_message: None,
            };
        }

        let data = match fs::read(&target) {
            Ok(d) => d,
            Err(e) => {
                return AntigravityHooksStatus {
                    hooks_path: target_str.clone(),
                    file_exists: true,
                    installed_events: Vec::new(),
                    missing_events: all_events,
                    is_fully_installed: false,
                    mcp_config_path,
                    mcp_installed,
                    error_message: Some(format!("Failed to read {target_str}: {e}")),
                };
            }
        };

        let is_empty = data.is_empty()
            || std::str::from_utf8(&data).is_ok_and(|s| s.trim().is_empty());
        if is_empty {
            return AntigravityHooksStatus {
                hooks_path: target_str,
                file_exists: true,
                installed_events: Vec::new(),
                missing_events: all_events,
                is_fully_installed: false,
                mcp_config_path,
                mcp_installed,
                error_message: None,
            };
        }

        let root: Value = match serde_json::from_slice(&data) {
            Ok(v) => v,
            Err(e) => {
                return AntigravityHooksStatus {
                    hooks_path: target_str,
                    file_exists: true,
                    installed_events: Vec::new(),
                    missing_events: all_events,
                    is_fully_installed: false,
                    mcp_config_path,
                    mcp_installed,
                    error_message: Some(format!("Invalid JSON: {e}")),
                };
            }
        };

        let Some(root_obj) = root.as_object() else {
            return AntigravityHooksStatus {
                hooks_path: target_str,
                file_exists: true,
                installed_events: Vec::new(),
                missing_events: all_events,
                is_fully_installed: false,
                mcp_config_path,
                mcp_installed,
                error_message: Some("Top-level hooks.json must be a JSON object".to_string()),
            };
        };

        let bin_path = tether_binary_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(CodexHooksInstaller::default_tether_binary_path);

        let managed_entry = root_obj
            .get(Self::MANAGED_HOOK_NAME)
            .and_then(Value::as_object);

        let is_enabled = managed_entry
            .and_then(|m| m.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let mut installed = Vec::new();
        let mut missing = Vec::new();

        for &ev in Self::MANAGED_EVENTS {
            let expected_cmd = Self::expected_command(&bin_path, ev);
            let found = is_enabled
                && managed_entry
                    .and_then(|m| m.get(ev))
                    .and_then(Value::as_array)
                    .is_some_and(|arr| {
                        arr.iter().any(|h| {
                            h.get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|c| c == expected_cmd)
                        })
                    });
            if found {
                installed.push(ev.to_string());
            } else {
                missing.push(ev.to_string());
            }
        }

        AntigravityHooksStatus {
            hooks_path: target_str,
            file_exists: true,
            is_fully_installed: missing.is_empty(),
            installed_events: installed,
            missing_events: missing,
            mcp_config_path,
            mcp_installed,
            error_message: None,
        }
    }

    pub fn install_now(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> Result<AntigravityHooksInstallResult, AntigravityHooksInstallerError> {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::install_with_env(hooks_path, tether_binary_path, &env, TetherTime::now())
    }

    pub fn install_with_env(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        env: &HashMap<String, String>,
        now: Timestamp,
    ) -> Result<AntigravityHooksInstallResult, AntigravityHooksInstallerError> {
        let target = match hooks_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(expand_tilde(p, env)),
            None => Self::default_hooks_path(env),
        };
        let target_str = target.to_string_lossy().to_string();

        let bin_path = tether_binary_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(CodexHooksInstaller::default_tether_binary_path);

        let existed = target.exists();
        let existing_bytes = if existed {
            fs::read(&target)
                .map_err(|e| AntigravityHooksInstallerError::IoFailure(e.to_string()))?
        } else {
            Vec::new()
        };

        let mut root_obj: Map<String, Value> = if existing_bytes.is_empty()
            || std::str::from_utf8(&existing_bytes).is_ok_and(|s| s.trim().is_empty())
        {
            Map::new()
        } else {
            let parsed: Value = serde_json::from_slice(&existing_bytes)
                .map_err(|e| AntigravityHooksInstallerError::InvalidJson(e.to_string()))?;
            match parsed {
                Value::Object(m) => m,
                _ => {
                    return Err(AntigravityHooksInstallerError::InvalidHooksStructure(
                        "Top-level Antigravity hooks.json must be a JSON object".to_string(),
                    ))
                }
            }
        };

        let mut desired_hook = Map::new();
        desired_hook.insert("enabled".to_string(), Value::Bool(true));
        let mut events_updated = Vec::new();

        for &ev in Self::MANAGED_EVENTS {
            let cmd = Self::expected_command(&bin_path, ev);
            desired_hook.insert(
                ev.to_string(),
                json!([
                    {
                        "type": "command",
                        "command": cmd,
                        "timeout": 5
                    }
                ]),
            );
            events_updated.push(ev.to_string());
        }

        let sibling_mcp = hooks_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|_| target.parent().map(|p| p.join("mcp_config.json").to_string_lossy().to_string()));
        let mcp_changed =
            Self::install_mcp_with_env(sibling_mcp.as_deref(), Some(&bin_path), env, now)
                .unwrap_or(false);

        let desired_val = Value::Object(desired_hook);
        let unchanged = root_obj.get(Self::MANAGED_HOOK_NAME) == Some(&desired_val) && existed;
        if unchanged {
            return Ok(AntigravityHooksInstallResult {
                hooks_path: target_str,
                backup_path: None,
                events_updated: Vec::new(),
                changed: mcp_changed,
            });
        }

        // Preserve every other top-level hook entry intact; only update "tether-sync"
        root_obj.insert(Self::MANAGED_HOOK_NAME.to_string(), desired_val);

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| AntigravityHooksInstallerError::IoFailure(e.to_string()))?;
        }

        let backup_path = if existed && !existing_bytes.is_empty() {
            let stamp = format_backup_timestamp(now);
            let bk = PathBuf::from(format!("{target_str}.bak.{stamp}"));
            fs::write(&bk, &existing_bytes)
                .map_err(|e| AntigravityHooksInstallerError::IoFailure(e.to_string()))?;
            Some(bk.to_string_lossy().to_string())
        } else {
            None
        };

        let serialized = serde_json::to_string_pretty(&Value::Object(root_obj))
            .map_err(|e| AntigravityHooksInstallerError::InvalidJson(e.to_string()))?
            + "\n";

        atomic_write(&target, serialized.as_bytes())?;

        Ok(AntigravityHooksInstallResult {
            hooks_path: target_str,
            backup_path,
            events_updated,
            changed: true,
        })
    }
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AntigravityHooksInstallerError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(".hooks.json.tmp.{}", new_uuid()));
    fs::write(&tmp, data).map_err(|e| AntigravityHooksInstallerError::IoFailure(e.to_string()))?;
    atomic_replace_file(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AntigravityHooksInstallerError::IoFailure(e.to_string())
    })
}
