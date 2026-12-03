use crate::domain::*;
use crate::handoff::dispatcher::*;
use crate::handoff::resolver::*;
use crate::handoff::text_sanitizer::{format_notification_hint, is_raw_uuid};
use crate::handoff::url_extractor::UrlExtractor;
use async_trait::async_trait;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandoffExecutionResult {
    pub plans: Vec<ResolvedHandoffPlan>,
    pub dispatched_notification: Option<NotificationPayload>,
    pub opened_urls: Vec<String>,
    pub focused_session_id: Option<String>,
    pub click_to_open_urls: Vec<String>,
}

#[async_trait]
pub trait HandoffExecuting: Send + Sync {
    async fn execute(
        &self,
        triggers: &[HandoffTrigger],
        context: HandoffContext,
        target: Option<&WorkspaceTarget>,
        rules: &[HandoffRule],
        event_id: Option<&str>,
    ) -> HandoffExecutionResult;
}

#[derive(Debug, Default)]
pub struct NoopHandoffExecutor;

#[async_trait]
impl HandoffExecuting for NoopHandoffExecutor {
    async fn execute(
        &self,
        _triggers: &[HandoffTrigger],
        _context: HandoffContext,
        _target: Option<&WorkspaceTarget>,
        _rules: &[HandoffRule],
        _event_id: Option<&str>,
    ) -> HandoffExecutionResult {
        HandoffExecutionResult::default()
    }
}

pub struct HandoffExecutor {
    notification_dispatcher: Arc<dyn NotificationDispatcher>,
    url_opener: Arc<dyn UrlOpener>,
    session_focuser: Arc<dyn SessionFocuser>,
    environment_monitor: Arc<dyn EnvironmentMonitor>,
}

impl HandoffExecutor {
    pub fn new(
        notification_dispatcher: Arc<dyn NotificationDispatcher>,
        url_opener: Arc<dyn UrlOpener>,
        session_focuser: Arc<dyn SessionFocuser>,
        environment_monitor: Arc<dyn EnvironmentMonitor>,
    ) -> Self {
        Self {
            notification_dispatcher,
            url_opener,
            session_focuser,
            environment_monitor,
        }
    }

    fn notify_mode_rank(mode: NotifyMode) -> u8 {
        match mode {
            NotifyMode::Silent => 0,
            NotifyMode::Banner => 1,
            NotifyMode::Persistent => 2,
        }
    }

    fn trigger_priority_rank(trigger: HandoffTrigger) -> u8 {
        match trigger {
            HandoffTrigger::OnTurnDone => 0,
            HandoffTrigger::OnWaitingInput => 1,
            HandoffTrigger::OnSessionFailed => 2,
            HandoffTrigger::OnAllSessionsDone => 3,
        }
    }

    fn agent_display_name(context: &HandoffContext) -> &'static str {
        match context.session.as_ref().map(|s| s.agent_type) {
            Some(AgentType::Antigravity) => "Antigravity",
            Some(AgentType::Codex) => "Codex",
            None => "Agent",
        }
    }

    fn meaningful_label(raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "Antigravity Session" || is_raw_uuid(trimmed) {
            None
        } else {
            Some(trimmed)
        }
    }

    fn workspace_basename(path: &str) -> Option<&str> {
        let trimmed = path.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return None;
        }
        Path::new(trimmed)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn is_generic_workspace_name(name: &str) -> bool {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "workspace" | "home" | "root" | "app" | "src" | "tmp" | "users" | "var"
        )
    }

    fn subject(context: &HandoffContext) -> String {
        if let Some(t) = context
            .task
            .as_ref()
            .map(|t| t.title.trim())
            .filter(|s| !s.is_empty())
        {
            return t.to_string();
        }
        if let Some(lbl) = context
            .session
            .as_ref()
            .and_then(|s| Self::meaningful_label(&s.label))
        {
            return lbl.to_string();
        }
        if let Some(p) = context
            .project
            .as_ref()
            .map(|p| p.name.trim())
            .filter(|s| !s.is_empty())
        {
            return p.to_string();
        }
        let ws_base = context
            .session
            .as_ref()
            .and_then(|s| s.workspace_path.as_deref())
            .and_then(Self::workspace_basename);
        if let Some(base) = ws_base.filter(|b| !Self::is_generic_workspace_name(b)) {
            return base.to_string();
        }
        if let Some(host) = context
            .session
            .as_ref()
            .and_then(|s| s.ssh_host.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return host.to_string();
        }
        if let Some(base) = ws_base {
            return base.to_string();
        }
        Self::agent_display_name(context).to_string()
    }

    fn title(trigger: HandoffTrigger, context: &HandoffContext) -> String {
        let base = Self::subject(context);
        let prefix = match trigger {
            HandoffTrigger::OnWaitingInput => "待介入",
            HandoffTrigger::OnSessionFailed => "会话失败",
            HandoffTrigger::OnAllSessionsDone => "待验收",
            HandoffTrigger::OnTurnDone => "本轮完成",
        };
        format!("{prefix} · {base}")
    }

    fn subtitle(trigger: HandoffTrigger, context: &HandoffContext) -> String {
        let subject = Self::subject(context);
        let agent = Self::agent_display_name(context);
        let mut parts: Vec<String> = Vec::new();

        if let Some(proj) = context
            .project
            .as_ref()
            .map(|p| p.name.trim())
            .filter(|s| !s.is_empty() && *s != subject)
        {
            parts.push(proj.to_string());
        }

        if let Some(sess) = context.session.as_ref() {
            let ssh_host = sess
                .ssh_host
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let ws_path = sess
                .workspace_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if let Some(host) = ssh_host {
                if host != subject {
                    parts.push(format!("{agent} (SSH: {host})"));
                } else if let Some(ws) = ws_path {
                    parts.push(format!("{agent} · {ws}"));
                } else {
                    parts.push(format!("{agent} (SSH)"));
                }
            } else if agent != subject {
                parts.push(agent.to_string());
            }

            if let Some(lbl) = Self::meaningful_label(&sess.label) {
                let proj_name = context
                    .project
                    .as_ref()
                    .map(|p| p.name.trim())
                    .unwrap_or("");
                if lbl != subject && lbl != proj_name {
                    parts.push(lbl.to_string());
                }
            }
        } else if agent != subject {
            parts.push(agent.to_string());
        }

        if !parts.is_empty() {
            parts.join(" · ")
        } else {
            match trigger {
                HandoffTrigger::OnWaitingInput => "等待人工输入/确认".to_string(),
                HandoffTrigger::OnTurnDone => "单轮执行完成".to_string(),
                HandoffTrigger::OnAllSessionsDone => "全部会话已完成，可验收".to_string(),
                HandoffTrigger::OnSessionFailed => "会话执行失败".to_string(),
            }
        }
    }

    fn body(trigger: HandoffTrigger, context: &HandoffContext) -> String {
        let subject = Self::subject(context);
        let task_title = context
            .task
            .as_ref()
            .map(|t| t.title.trim())
            .unwrap_or("");
        let sess_label = context
            .session
            .as_ref()
            .map(|s| s.label.trim())
            .unwrap_or("");

        if let Some(raw_hint) = context
            .session
            .as_ref()
            .map(|s| s.last_hint.as_str())
        {
            let clean_hint = format_notification_hint(raw_hint, 220);
            if !clean_hint.is_empty()
                && clean_hint != subject
                && clean_hint != task_title
                && clean_hint != sess_label
            {
                return clean_hint;
            }
        }

        match trigger {
            HandoffTrigger::OnWaitingInput => "需要你审批、授权或补充输入".to_string(),
            HandoffTrigger::OnSessionFailed => "执行出错中断，需要查看处理".to_string(),
            HandoffTrigger::OnAllSessionsDone => "全部关联会话已完成，可以验收".to_string(),
            HandoffTrigger::OnTurnDone => "本轮执行已结束，可点击查看结果".to_string(),
        }
    }
}

#[async_trait]
impl HandoffExecuting for HandoffExecutor {
    async fn execute(
        &self,
        triggers: &[HandoffTrigger],
        context: HandoffContext,
        target: Option<&WorkspaceTarget>,
        rules: &[HandoffRule],
        event_id: Option<&str>,
    ) -> HandoffExecutionResult {
        if triggers.is_empty() {
            return HandoffExecutionResult::default();
        }
        if context.session.as_ref().is_some_and(|s| s.ignored)
            || context.task.as_ref().is_some_and(|t| t.status.is_terminal())
        {
            return HandoffExecutionResult::default();
        }

        let mut unique_triggers = Vec::new();
        let mut seen = HashSet::new();
        for &trigger in triggers {
            if seen.insert(trigger) {
                unique_triggers.push(trigger);
            }
        }

        let detected_env = self
            .environment_monitor
            .current_environment(context.session.as_ref())
            .await;
        let mut effective_context = context;
        effective_context.environment = HandoffEnvironment {
            is_dnd_active: effective_context.environment.is_dnd_active
                || detected_env.is_dnd_active,
            is_target_app_frontmost: effective_context.environment.is_target_app_frontmost
                || detected_env.is_target_app_frontmost,
        };

        let plans: Vec<ResolvedHandoffPlan> = unique_triggers
            .iter()
            .map(|&trigger| HandoffResolver::resolve(trigger, &effective_context, rules))
            .collect();

        let auto_slices: Vec<&[String]> = plans.iter().map(|p| p.auto_open_urls.as_slice()).collect();
        let click_slices: Vec<&[String]> =
            plans.iter().map(|p| p.click_to_open_urls.as_slice()).collect();
        let auto_open_urls = UrlExtractor::merge_and_deduplicate(&auto_slices);
        let click_to_open_urls = UrlExtractor::merge_and_deduplicate(&click_slices);

        let mut opened_urls = Vec::new();
        for url in &auto_open_urls {
            if self.url_opener.open(url).await {
                opened_urls.push(url.clone());
            }
        }

        let mut focused_session_id = None;
        let should_focus = plans
            .iter()
            .any(|p| p.effective_actions.contains(&HandoffAction::FocusSession));
        if should_focus {
            if let Some(session) = effective_context.session.as_ref() {
                if self.session_focuser.focus(session, target).await {
                    focused_session_id = Some(session.id.clone());
                }
            }
        }

        let mut notify_candidates: Vec<(HandoffTrigger, NotifyMode, bool)> = Vec::new();
        for plan in &plans {
            for action in &plan.effective_actions {
                if let HandoffAction::Notify { mode, sound } = *action {
                    if mode != NotifyMode::Silent {
                        notify_candidates.push((plan.trigger, mode, sound));
                    }
                }
            }
        }

        let mut dispatched_notification = None;
        if !notify_candidates.is_empty() {
            let best_mode = notify_candidates
                .iter()
                .map(|c| c.1)
                .max_by_key(|&m| Self::notify_mode_rank(m))
                .unwrap_or(NotifyMode::Persistent);
            let any_sound = notify_candidates.iter().any(|c| c.2);
            let primary_trigger = notify_candidates
                .iter()
                .map(|c| c.0)
                .max_by_key(|&t| Self::trigger_priority_rank(t))
                .unwrap_or(unique_triggers[0]);

            let title = Self::title(primary_trigger, &effective_context);

            let subtitle = Self::subtitle(primary_trigger, &effective_context);
            let body = Self::body(primary_trigger, &effective_context);
            let identifier = event_id.map(str::to_string).unwrap_or_else(|| {
                format!(
                    "{}-{}",
                    effective_context
                        .session
                        .as_ref()
                        .map(|s| s.id.as_str())
                        .unwrap_or("tether"),
                    primary_trigger.as_str()
                )
            });

            let payload = NotificationPayload {
                identifier,
                category_identifier: NotificationPayload::DEFAULT_CATEGORY_IDENTIFIER.to_string(),
                title,
                subtitle: Some(subtitle),
                body,
                mode: best_mode,
                sound: best_mode != NotifyMode::Silent && any_sound,
                trigger: primary_trigger,
                task_id: effective_context.task.as_ref().map(|t| t.id.clone()),
                session_id: effective_context.session.as_ref().map(|s| s.id.clone()),
                primary_url: click_to_open_urls.first().cloned(),
                click_to_open_urls: click_to_open_urls.clone(),
            };
            self.notification_dispatcher.dispatch(payload.clone()).await;
            dispatched_notification = Some(payload);
        }

        HandoffExecutionResult {
            plans,
            dispatched_notification,
            opened_urls,
            focused_session_id,
            click_to_open_urls,
        }
    }
}
