use crate::domain::entities::*;
use crate::domain::enums::*;
use crate::handoff::url_extractor::UrlExtractor;
use std::collections::HashSet;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DomainValidationError {
    #[error("Project name must not be empty.")]
    EmptyProjectName,
    #[error("Task title must not be empty.")]
    EmptyTaskTitle,
    #[error("Checklist item text must not be empty.")]
    EmptyChecklistItemText,
    #[error("Workspace target label must not be empty.")]
    EmptyTargetLabel,
    #[error("Workspace target project_id must not be empty.")]
    EmptyTargetProjectId,
    #[error("SSH host is required when environment_mode is client_ssh.")]
    MissingSshHost,
    #[error("Either workspace_path or agent_project_id is required.")]
    MissingTargetLocation,
    #[error("external_session_id must not be empty.")]
    EmptyExternalSessionId,
    #[error("Global handoff rules must not specify scope_id.")]
    InvalidGlobalScopeId,
    #[error("Non-global handoff rules require scope_id.")]
    MissingScopeId,
    #[error("Invalid http/https URL: {0}")]
    InvalidUrl(String),
    #[error("A task cannot be mounted as a subtask of itself.")]
    SelfParentTask,
}

fn trim_non_empty(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn normalize_and_validate_urls(raw_urls: &[String]) -> Result<Vec<String>, DomainValidationError> {
    let mut validated = Vec::new();
    for raw in raw_urls {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(valid) = UrlExtractor::validate_explicit_url(trimmed) else {
            return Err(DomainValidationError::InvalidUrl(raw.clone()));
        };
        validated.push(valid);
    }
    Ok(UrlExtractor::validate_explicit_urls(&validated))
}

impl Project {
    pub fn validated(&self) -> Result<Self, DomainValidationError> {
        let mut copy = self.clone();
        copy.name = copy.name.trim().to_string();
        if copy.name.is_empty() {
            return Err(DomainValidationError::EmptyProjectName);
        }
        let icon = copy.color_or_icon.trim();
        copy.color_or_icon = if icon.is_empty() {
            "folder".to_string()
        } else {
            icon.to_string()
        };
        copy.default_target_id = trim_non_empty(&copy.default_target_id);
        copy.post_actions.urls = normalize_and_validate_urls(&copy.post_actions.urls)?;
        Ok(copy)
    }
}

impl WorkspaceTarget {
    pub fn validated(&self) -> Result<Self, DomainValidationError> {
        let mut copy = self.clone();
        copy.project_id = copy.project_id.trim().to_string();
        if copy.project_id.is_empty() {
            return Err(DomainValidationError::EmptyTargetProjectId);
        }
        copy.label = copy.label.trim().to_string();
        if copy.label.is_empty() {
            return Err(DomainValidationError::EmptyTargetLabel);
        }
        copy.ssh_host = trim_non_empty(&copy.ssh_host);
        copy.agent_project_id = trim_non_empty(&copy.agent_project_id);
        copy.environment_id = trim_non_empty(&copy.environment_id);
        copy.workspace_path = copy.workspace_path.trim().to_string();

        if copy.environment_mode == EnvironmentMode::ClientSsh && copy.ssh_host.is_none() {
            return Err(DomainValidationError::MissingSshHost);
        }
        if copy.workspace_path.is_empty() && copy.agent_project_id.is_none() {
            return Err(DomainValidationError::MissingTargetLocation);
        }
        Ok(copy)
    }
}

impl TodoTask {
    pub fn validated(&self) -> Result<Self, DomainValidationError> {
        let mut copy = self.clone();
        copy.project_id = trim_non_empty(&copy.project_id);
        copy.parent_task_id = trim_non_empty(&copy.parent_task_id);
        if copy.parent_task_id.as_deref() == Some(copy.id.as_str()) {
            return Err(DomainValidationError::SelfParentTask);
        }
        copy.title = copy.title.trim().to_string();
        if copy.title.is_empty() {
            return Err(DomainValidationError::EmptyTaskTitle);
        }

        let mut normalized_tags = Vec::new();
        let mut seen_tags = HashSet::new();
        for raw_tag in &copy.tags {
            let trimmed = raw_tag.trim();
            if trimmed.is_empty() {
                continue;
            }
            if seen_tags.insert(trimmed.to_string()) {
                normalized_tags.push(trimmed.to_string());
            }
        }
        copy.tags = normalized_tags;

        let mut normalized_checklist = Vec::with_capacity(copy.checklist.len());
        for item in &copy.checklist {
            let text = item.text.trim();
            if text.is_empty() {
                return Err(DomainValidationError::EmptyChecklistItemText);
            }
            let mut updated = item.clone();
            updated.text = text.to_string();
            normalized_checklist.push(updated);
        }
        copy.checklist = normalized_checklist;

        copy.post_actions.urls = normalize_and_validate_urls(&copy.post_actions.urls)?;
        Ok(copy)
    }
}

impl AgentSession {
    pub fn validated(&self) -> Result<Self, DomainValidationError> {
        let mut copy = self.clone();
        copy.task_id = trim_non_empty(&copy.task_id);
        let mut norm_task_ids = Vec::new();
        let mut seen_tids = HashSet::new();
        if let Some(ref tid) = copy.task_id {
            if seen_tids.insert(tid.clone()) {
                norm_task_ids.push(tid.clone());
            }
        }
        for tid in &copy.task_ids {
            let trimmed = tid.trim();
            if !trimmed.is_empty() && seen_tids.insert(trimmed.to_string()) {
                norm_task_ids.push(trimmed.to_string());
            }
        }
        for b in &copy.task_bindings {
            let trimmed = b.task_id.trim();
            if !trimmed.is_empty() && seen_tids.insert(trimmed.to_string()) {
                norm_task_ids.push(trimmed.to_string());
            }
        }
        copy.task_ids = norm_task_ids;
        if copy.task_id.is_none() {
            copy.task_id = copy.task_ids.first().cloned();
        }
        copy.target_id = trim_non_empty(&copy.target_id);
        copy.external_session_id = copy.external_session_id.trim().to_string();
        if copy.external_session_id.is_empty() {
            return Err(DomainValidationError::EmptyExternalSessionId);
        }
        copy.label = copy.label.trim().to_string();
        let trimmed_hint = copy.last_hint.trim();
        copy.last_hint = trimmed_hint.chars().take(512).collect();
        copy.ssh_host = trim_non_empty(&copy.ssh_host);
        copy.workspace_path = trim_non_empty(&copy.workspace_path);
        copy.environment_id = trim_non_empty(&copy.environment_id);
        copy.extracted_urls = normalize_and_validate_urls(&copy.extracted_urls)?;
        Ok(copy)
    }
}

impl HandoffRule {
    pub fn validated(&self) -> Result<Self, DomainValidationError> {
        let mut copy = self.clone();
        let normalized_scope_id = trim_non_empty(&copy.scope_id);
        match copy.scope {
            HandoffScope::Global => {
                if normalized_scope_id.is_some() {
                    return Err(DomainValidationError::InvalidGlobalScopeId);
                }
                copy.scope_id = None;
            }
            HandoffScope::Project | HandoffScope::Task | HandoffScope::Session => {
                let Some(id) = normalized_scope_id else {
                    return Err(DomainValidationError::MissingScopeId);
                };
                copy.scope_id = Some(id);
            }
        }
        Ok(copy)
    }
}
