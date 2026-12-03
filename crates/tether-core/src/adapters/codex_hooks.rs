use crate::adapters::types::{atomic_replace_file, expand_tilde, home_directory, is_executable_file};
use crate::domain::{format_backup_timestamp, new_uuid, TetherTime, Timestamp};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CodexHooksInstallerError {
    #[error("Invalid Codex hooks JSON: {0}")]
    InvalidJson(String),
    #[error("Invalid Codex hooks structure: {0}")]
    InvalidHooksStructure(String),
    #[error("Codex hooks I/O failure: {0}")]
    IoFailure(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexHooksInstallResult {
    pub hooks_path: String,
    pub backup_path: Option<String>,
    pub events_updated: Vec<String>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexHooksStatus {
    pub hooks_path: String,
    pub file_exists: bool,
    pub installed_events: Vec<String>,
    pub missing_events: Vec<String>,
    pub is_fully_installed: bool,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManagedEventSpec {
    pub event_name: &'static str,
    pub matcher: Option<&'static str>,
}

pub struct CodexHooksInstaller;

impl CodexHooksInstaller {
    pub const MANAGED_EVENTS: &'static [ManagedEventSpec] = &[
        ManagedEventSpec {
            event_name: "SessionStart",
            matcher: None,
        },
        ManagedEventSpec {
            event_name: "UserPromptSubmit",
            matcher: None,
        },
        ManagedEventSpec {
            event_name: "PermissionRequest",
            matcher: Some("*"),
        },
        ManagedEventSpec {
            event_name: "PostToolUse",
            matcher: None,
        },
        ManagedEventSpec {
            event_name: "Stop",
            matcher: None,
        },
    ];

    pub fn default_hooks_path(env: &HashMap<String, String>) -> PathBuf {
        if let Some(codex_home) = env
            .get("CODEX_HOME")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return PathBuf::from(expand_tilde(codex_home, env)).join("hooks.json");
        }
        home_directory(env).join(".codex/hooks.json")
    }

    pub fn default_tether_binary_path() -> String {
        let current_exe = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().to_string());
        let arg0 = std::env::args().next();
        let path_env = std::env::var("PATH").ok();
        Self::default_tether_binary_path_with(
            current_exe.as_deref(),
            arg0.as_deref(),
            path_env.as_deref(),
        )
    }

    pub fn default_tether_binary_path_with(
        process_exe: Option<&str>,
        arg0: Option<&str>,
        path_env: Option<&str>,
    ) -> String {
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut push_candidate = |p: PathBuf| {
            if let Ok(resolved) = fs::canonicalize(&p) {
                if !candidates.contains(&resolved) {
                    candidates.push(resolved);
                }
            }
            if !candidates.contains(&p) {
                candidates.push(p);
            }
        };

        if let Some(exe) = process_exe.filter(|s| !s.is_empty()) {
            push_candidate(PathBuf::from(exe));
        }
        if let Some(a0) = arg0.filter(|s| !s.is_empty()) {
            if a0.contains('/') || a0.contains('\\') {
                push_candidate(PathBuf::from(a0));
            } else if let Some(pe) = path_env {
                for dir in std::env::split_paths(pe) {
                    let base = if dir.as_os_str().is_empty() {
                        PathBuf::from(".")
                    } else {
                        dir
                    };
                    let cand = base.join(a0);
                    if is_executable(&cand) {
                        push_candidate(cand);
                        break;
                    }
                    #[cfg(windows)]
                    {
                        let cand_exe = base.join(format!("{a0}.exe"));
                        if is_executable(&cand_exe) {
                            push_candidate(cand_exe);
                            break;
                        }
                    }
                }
            }
        }

        #[cfg(windows)]
        const TETHER_BIN_NAME: &str = "tether.exe";
        #[cfg(not(windows))]
        const TETHER_BIN_NAME: &str = "tether";

        for exe_path in &candidates {
            let Some(dir) = exe_path.parent() else {
                continue;
            };
            // Prefer Contents/Helpers/tether when invoked from Tether.app/Contents/MacOS/{Tether,tether-ctl,...}
            if let Some(contents) = dir.parent() {
                let helpers_cand = contents.join("Helpers").join(TETHER_BIN_NAME);
                if is_exact_case_executable(&helpers_cand, TETHER_BIN_NAME) {
                    return helpers_cand.to_string_lossy().to_string();
                }
            }
            #[cfg(windows)]
            {
                // On Windows, NSIS installs `Tether.exe` and `tether.exe` side-by-side in the app directory
                // (or `tether.exe` inside a `Helpers` subfolder).
                let sibling_win = dir.join(TETHER_BIN_NAME);
                if is_executable(&sibling_win) {
                    return sibling_win.to_string_lossy().to_string();
                }
                let sub_helpers = dir.join("Helpers").join(TETHER_BIN_NAME);
                if is_executable(&sub_helpers) {
                    return sub_helpers.to_string_lossy().to_string();
                }
            }
            let file_name = exe_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if matches!(
                file_name,
                "tether" | "tether-ctl" | "tether-mcp" | "tether.exe" | "tether-ctl.exe" | "tether-mcp.exe"
            ) {
                let sibling = dir.join(TETHER_BIN_NAME);
                if is_exact_case_executable(&sibling, TETHER_BIN_NAME) {
                    return sibling.to_string_lossy().to_string();
                }
            }
        }

        for exe_path in &candidates {
            let file_name = exe_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if matches!(
                file_name,
                "tether" | "tether-ctl" | "tether-mcp" | "tether.exe" | "tether-ctl.exe" | "tether-mcp.exe"
            ) && is_executable(exe_path)
            {
                return exe_path.to_string_lossy().to_string();
            }
        }

        #[cfg(target_os = "macos")]
        {
            let app_helpers = Path::new("/Applications/Tether.app/Contents/Helpers/tether");
            if is_exact_case_executable(app_helpers, "tether") {
                return app_helpers.to_string_lossy().to_string();
            }
            let app_macos = Path::new("/Applications/Tether.app/Contents/MacOS/tether");
            if is_exact_case_executable(app_macos, "tether") {
                return app_macos.to_string_lossy().to_string();
            }
        }
        #[cfg(windows)]
        {
            for env_key in ["LOCALAPPDATA", "ProgramFiles", "PROGRAMFILES"] {
                if let Some(base) = std::env::var_os(env_key).filter(|s| !s.is_empty()) {
                    for rel in [
                        Path::new("Tether").join(TETHER_BIN_NAME),
                        Path::new("Programs").join("Tether").join(TETHER_BIN_NAME),
                    ] {
                        let cand = PathBuf::from(&base).join(rel);
                        if is_executable(&cand) {
                            return cand.to_string_lossy().to_string();
                        }
                    }
                }
            }
        }
        TETHER_BIN_NAME.to_string()
    }

    pub fn shell_quoted(path: &str) -> String {
        #[cfg(windows)]
        {
            format!("\"{}\"", path.replace('"', "\\\""))
        }
        #[cfg(not(windows))]
        {
            format!("'{}'", path.replace('\'', "'\\''"))
        }
    }

    pub fn expected_command(tether_binary_path: &str, event_name: &str) -> String {
        format!(
            "{} hook --agent codex --event {}",
            Self::shell_quoted(tether_binary_path),
            event_name
        )
    }

    pub fn is_tether_hook_command(command: &str) -> bool {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(
                r#"(?:^|[/\\\s'"])tether(?:-ctl)?(?:\.exe)?['"]?\s+hook\b[^\n]*--agent(?:=|\s+)codex\b"#,
            )
            .expect("valid tether hook regex")
        });
        re.is_match(command)
    }

    pub fn inspect_status(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> CodexHooksStatus {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::inspect_status_with_env(hooks_path, tether_binary_path, &env)
    }

    pub fn inspect_status_with_env(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        env: &HashMap<String, String>,
    ) -> CodexHooksStatus {
        let all_events: Vec<String> = Self::MANAGED_EVENTS
            .iter()
            .map(|e| e.event_name.to_string())
            .collect();

        let requested = match hooks_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(expand_tilde(p, env)),
            None => Self::default_hooks_path(env),
        };

        let target = match resolve_target_path(&requested) {
            Ok(p) => p,
            Err(err) => {
                return CodexHooksStatus {
                    hooks_path: requested.to_string_lossy().to_string(),
                    file_exists: false,
                    installed_events: Vec::new(),
                    missing_events: all_events,
                    is_fully_installed: false,
                    error_message: Some(err.to_string()),
                };
            }
        };

        let target_str = target.to_string_lossy().to_string();
        if !target.exists() {
            return CodexHooksStatus {
                hooks_path: target_str,
                file_exists: false,
                installed_events: Vec::new(),
                missing_events: all_events,
                is_fully_installed: false,
                error_message: None,
            };
        }

        let data = match fs::read(&target) {
            Ok(d) => d,
            Err(e) => {
                return CodexHooksStatus {
                    hooks_path: target_str.clone(),
                    file_exists: true,
                    installed_events: Vec::new(),
                    missing_events: all_events,
                    is_fully_installed: false,
                    error_message: Some(format!("Failed to read {target_str}: {e}")),
                };
            }
        };

        let is_empty = data.is_empty()
            || std::str::from_utf8(&data).is_ok_and(|s| s.trim().is_empty());

        let root_map: Map<String, Value> = if is_empty {
            Map::new()
        } else {
            match serde_json::from_slice::<Value>(&data) {
                Ok(Value::Object(m)) => m,
                Ok(_) => {
                    return CodexHooksStatus {
                        hooks_path: target_str,
                        file_exists: true,
                        installed_events: Vec::new(),
                        missing_events: all_events,
                        is_fully_installed: false,
                        error_message: Some("Top-level JSON value must be an object".to_string()),
                    };
                }
                Err(e) => {
                    return CodexHooksStatus {
                        hooks_path: target_str,
                        file_exists: true,
                        installed_events: Vec::new(),
                        missing_events: all_events,
                        is_fully_installed: false,
                        error_message: Some(format!("Invalid Codex hooks JSON: {e}")),
                    };
                }
            }
        };

        let hooks_map: Map<String, Value> = match root_map.get("hooks") {
            None => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => {
                return CodexHooksStatus {
                    hooks_path: target_str,
                    file_exists: true,
                    installed_events: Vec::new(),
                    missing_events: all_events,
                    is_fully_installed: false,
                    error_message: Some("\"hooks\" must be a JSON object".to_string()),
                };
            }
        };

        let explicit_bin = tether_binary_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| expand_tilde(p, env));

        let mut installed_events = Vec::new();
        let mut missing_events = Vec::new();
        let mut structure_error = None;

        for spec in Self::MANAGED_EVENTS {
            let Some(raw_groups) = hooks_map.get(spec.event_name) else {
                missing_events.push(spec.event_name.to_string());
                continue;
            };
            let Some(groups) = raw_groups.as_array() else {
                missing_events.push(spec.event_name.to_string());
                structure_error = Some(format!(
                    "\"{}\" must be an array of rule groups",
                    spec.event_name
                ));
                continue;
            };

            let expected_cmd = explicit_bin
                .as_deref()
                .map(|bin| Self::expected_command(bin, spec.event_name));

            let is_installed = groups.iter().any(|group| {
                let Some(group_obj) = group.as_object() else {
                    return false;
                };
                if let Some(req_matcher) = spec.matcher {
                    if group_obj.get("matcher").and_then(Value::as_str) != Some(req_matcher) {
                        return false;
                    }
                }
                let Some(hooks) = group_obj.get("hooks").and_then(Value::as_array) else {
                    return false;
                };
                hooks.iter().any(|hook| {
                    let Some(cmd) = hook
                        .as_object()
                        .and_then(|h| h.get("command"))
                        .and_then(Value::as_str)
                    else {
                        return false;
                    };
                    if !Self::is_tether_hook_command(cmd) {
                        return false;
                    }
                    match expected_cmd.as_deref() {
                        Some(exp) => cmd == exp,
                        None => true,
                    }
                })
            });

            if is_installed {
                installed_events.push(spec.event_name.to_string());
            } else {
                missing_events.push(spec.event_name.to_string());
            }
        }

        CodexHooksStatus {
            hooks_path: target_str,
            file_exists: true,
            installed_events,
            missing_events: missing_events.clone(),
            is_fully_installed: missing_events.is_empty() && structure_error.is_none(),
            error_message: structure_error,
        }
    }

    pub fn install(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        now: Timestamp,
    ) -> Result<CodexHooksInstallResult, CodexHooksInstallerError> {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::install_with_env(hooks_path, tether_binary_path, now, &env)
    }

    pub fn install_with_env(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        now: Timestamp,
        env: &HashMap<String, String>,
    ) -> Result<CodexHooksInstallResult, CodexHooksInstallerError> {
        let requested = match hooks_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(expand_tilde(p, env)),
            None => Self::default_hooks_path(env),
        };
        let target = resolve_target_path(&requested)?;
        let target_str = target.to_string_lossy().to_string();

        let binary_path = tether_binary_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| expand_tilde(p, env))
            .unwrap_or_else(Self::default_tether_binary_path);

        let file_exists = target.exists();
        let mut original_data: Option<Vec<u8>> = None;
        let mut root: Map<String, Value> = Map::new();

        if file_exists {
            let data = fs::read(&target).map_err(|e| {
                CodexHooksInstallerError::IoFailure(format!("Failed to read {target_str}: {e}"))
            })?;
            let is_empty = data.is_empty()
                || std::str::from_utf8(&data).is_ok_and(|s| s.trim().is_empty());
            if !is_empty {
                let parsed: Value = serde_json::from_slice(&data)
                    .map_err(|e| CodexHooksInstallerError::InvalidJson(e.to_string()))?;
                match parsed {
                    Value::Object(m) => root = m,
                    _ => {
                        return Err(CodexHooksInstallerError::InvalidJson(
                            "Top-level JSON value must be an object".to_string(),
                        ))
                    }
                }
            }
            original_data = Some(data);
        }

        let mut hooks_dict: Map<String, Value> = match root.get("hooks") {
            None => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => {
                return Err(CodexHooksInstallerError::InvalidHooksStructure(
                    "\"hooks\" must be a JSON object".to_string(),
                ));
            }
        };

        let mut events_updated = Vec::new();
        let mut any_changed = !file_exists;

        for spec in Self::MANAGED_EVENTS {
            let expected_cmd = Self::expected_command(&binary_path, spec.event_name);
            let mut hook_entry = Map::new();
            hook_entry.insert("type".to_string(), Value::String("command".to_string()));
            hook_entry.insert("command".to_string(), Value::String(expected_cmd));
            hook_entry.insert("timeout".to_string(), Value::Number(2.into()));

            let mut canonical_group = Map::new();
            canonical_group.insert(
                "hooks".to_string(),
                Value::Array(vec![Value::Object(hook_entry)]),
            );
            if let Some(matcher) = spec.matcher {
                canonical_group.insert("matcher".to_string(), Value::String(matcher.to_string()));
            }
            let canonical_val = Value::Object(canonical_group);

            let existing_groups: Vec<Value> = match hooks_dict.get(spec.event_name) {
                None => Vec::new(),
                Some(Value::Array(arr)) => {
                    if !arr.iter().all(Value::is_object) {
                        return Err(CodexHooksInstallerError::InvalidHooksStructure(format!(
                            "\"{}\" must be an array of rule groups",
                            spec.event_name
                        )));
                    }
                    arr.clone()
                }
                Some(_) => {
                    return Err(CodexHooksInstallerError::InvalidHooksStructure(format!(
                        "\"{}\" must be an array of rule groups",
                        spec.event_name
                    )));
                }
            };

            let mut cleaned_groups = Vec::new();
            let mut matching_canonical_count = 0usize;
            let mut found_non_matching_tether = false;

            for group_val in existing_groups {
                let Some(group_obj) = group_val.as_object() else {
                    cleaned_groups.push(group_val);
                    continue;
                };
                let Some(group_hooks) = group_obj.get("hooks").and_then(Value::as_array) else {
                    cleaned_groups.push(group_val);
                    continue;
                };

                let mut non_tether_hooks = Vec::new();
                let mut tether_hooks = Vec::new();
                for hook in group_hooks {
                    let is_tether = hook
                        .as_object()
                        .and_then(|h| h.get("command"))
                        .and_then(Value::as_str)
                        .is_some_and(Self::is_tether_hook_command);
                    if is_tether {
                        tether_hooks.push(hook.clone());
                    } else {
                        non_tether_hooks.push(hook.clone());
                    }
                }

                if tether_hooks.is_empty() {
                    cleaned_groups.push(group_val);
                } else {
                    if non_tether_hooks.is_empty()
                        && tether_hooks.len() == 1
                        && group_val == canonical_val
                    {
                        matching_canonical_count += 1;
                    } else {
                        found_non_matching_tether = true;
                    }

                    if !non_tether_hooks.is_empty() {
                        let mut preserved = group_obj.clone();
                        preserved.insert("hooks".to_string(), Value::Array(non_tether_hooks));
                        cleaned_groups.push(Value::Object(preserved));
                    }
                }
            }

            let is_already_canonical = !found_non_matching_tether && matching_canonical_count == 1;
            if !is_already_canonical {
                cleaned_groups.push(canonical_val);
                hooks_dict.insert(spec.event_name.to_string(), Value::Array(cleaned_groups));
                events_updated.push(spec.event_name.to_string());
                any_changed = true;
            }
        }

        if !any_changed {
            return Ok(CodexHooksInstallResult {
                hooks_path: target_str,
                backup_path: None,
                events_updated: Vec::new(),
                changed: false,
            });
        }

        root.insert("hooks".to_string(), Value::Object(hooks_dict));
        let mut serialized = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| {
            CodexHooksInstallerError::IoFailure(format!("Failed to serialize hooks JSON: {e}"))
        })?;
        serialized.push(b'\n');

        let mut backup_path: Option<String> = None;
        if file_exists {
            if let Some(existing_bytes) = original_data {
                let backup_url = make_backup_path(&target, now)?;
                fs::write(&backup_url, &existing_bytes).map_err(|e| {
                    let _ = fs::remove_file(&backup_url);
                    CodexHooksInstallerError::IoFailure(format!(
                        "Failed to write backup {}: {e}",
                        backup_url.display()
                    ))
                })?;
                #[cfg(unix)]
                let _ = fs::set_permissions(&backup_url, fs::Permissions::from_mode(0o600));
                if !backup_url.exists() {
                    return Err(CodexHooksInstallerError::IoFailure(format!(
                        "Backup verification failed at {}",
                        backup_url.display()
                    )));
                }
                backup_path = Some(backup_url.to_string_lossy().to_string());
            }
        }

        let parent_dir = target.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent_dir).map_err(|e| {
            CodexHooksInstallerError::IoFailure(format!(
                "Failed to create directory {}: {e}",
                parent_dir.display()
            ))
        })?;

        let file_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("hooks.json");
        let tmp_path = parent_dir.join(format!(".{file_name}.tmp.{}", new_uuid()));
        let write_res = (|| -> Result<(), std::io::Error> {
            fs::write(&tmp_path, &serialized)?;
            #[cfg(unix)]
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
            atomic_replace_file(&tmp_path, &target)?;
            #[cfg(unix)]
            fs::set_permissions(&target, fs::Permissions::from_mode(0o600))?;
            Ok(())
        })();

        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp_path);
            if let Some(ref bp) = backup_path {
                if target.exists() {
                    let _ = fs::remove_file(bp);
                }
            }
            return Err(CodexHooksInstallerError::IoFailure(format!(
                "Failed to write {target_str}: {e}"
            )));
        }

        Ok(CodexHooksInstallResult {
            hooks_path: target_str,
            backup_path,
            events_updated,
            changed: true,
        })
    }

    pub fn install_now(
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
    ) -> Result<CodexHooksInstallResult, CodexHooksInstallerError> {
        Self::install(hooks_path, tether_binary_path, TetherTime::now())
    }
}

fn is_executable(path: &Path) -> bool {
    is_executable_file(path)
}

fn is_exact_case_executable(path: &Path, expected_name: &str) -> bool {
    if !is_executable(path) {
        return false;
    }
    #[cfg(windows)]
    {
        let _ = expected_name;
        true
    }
    #[cfg(not(windows))]
    {
        let Some(parent) = path.parent() else {
            return false;
        };
        let Ok(entries) = fs::read_dir(parent) else {
            return false;
        };
        entries
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_str() == Some(expected_name))
    }
}

fn make_backup_path(target: &Path, now: Timestamp) -> Result<PathBuf, CodexHooksInstallerError> {
    let stamp = format_backup_timestamp(now);
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("hooks.json");
    let base = format!("{name}.bak.{stamp}");
    let primary = dir.join(&base);
    if !primary.exists() {
        return Ok(primary);
    }
    for idx in 1..=1000 {
        let cand = dir.join(format!("{base}-{idx}"));
        if !cand.exists() {
            return Ok(cand);
        }
    }
    Err(CodexHooksInstallerError::IoFailure(format!(
        "Could not allocate unique backup filename for {}",
        target.display()
    )))
}

fn resolve_target_path(requested: &Path) -> Result<PathBuf, CodexHooksInstallerError> {
    let Ok(meta) = fs::symlink_metadata(requested) else {
        return Ok(requested.to_path_buf());
    };
    if !meta.file_type().is_symlink() {
        return Ok(requested.to_path_buf());
    }
    if requested.exists() {
        if let Ok(resolved) = fs::canonicalize(requested) {
            return Ok(resolved);
        }
    }
    // Dangling symlink: follow hops up to 32
    let mut current = requested.to_path_buf();
    for _ in 0..32 {
        let Ok(m) = fs::symlink_metadata(&current) else {
            return Ok(current);
        };
        if !m.file_type().is_symlink() {
            return Ok(current);
        }
        let dest = fs::read_link(&current).map_err(|e| {
            CodexHooksInstallerError::IoFailure(format!(
                "Failed to resolve symlink {}: {e}",
                current.display()
            ))
        })?;
        current = if dest.is_absolute() {
            dest
        } else {
            current
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(dest)
        };
    }
    Err(CodexHooksInstallerError::IoFailure(format!(
        "Symlink loop detected at {}",
        requested.display()
    )))
}
