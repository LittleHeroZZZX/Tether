use crate::domain::*;
use crate::handoff::dispatcher::*;
use crate::handoff::resolver::*;
use crate::handoff::url_extractor::UrlExtractor;
use async_trait::async_trait;
use std::collections::HashSet;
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

    fn title(trigger: HandoffTrigger, context: &HandoffContext) -> String {
        let base = context
            .task
            .as_ref()
            .map(|t| t.title.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                context
                    .session
                    .as_ref()
                    .map(|s| s.label.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                context
                    .project
                    .as_ref()
                    .map(|p| p.name.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Tether".to_string());

        let prefix = match trigger {
            HandoffTrigger::OnWaitingInput => "待介入",
            HandoffTrigger::OnSessionFailed => "会话失败",
            HandoffTrigger::OnAllSessionsDone => "待验收",
            HandoffTrigger::OnTurnDone => "本轮完成",
        };
        format!("{prefix} · {base}")
    }

    fn subtitle(trigger: HandoffTrigger, context: &HandoffContext) -> String {
        let agent = match context.session.as_ref().map(|s| s.agent_type) {
            Some(AgentType::Antigravity) => "Antigravity",
            Some(AgentType::Codex) => "Codex",
            None => "Agent",
        };
        let trigger_text = match trigger {
            HandoffTrigger::OnWaitingInput => "等待人工输入/确认",
            HandoffTrigger::OnTurnDone => "单轮执行完成",
            HandoffTrigger::OnAllSessionsDone => "全部会话已完成，可验收",
            HandoffTrigger::OnSessionFailed => "会话执行失败",
        };
        if let Some(proj) = context.project.as_ref().filter(|p| !p.name.is_empty()) {
            format!("{} · {} · {}", proj.name, agent, trigger_text)
        } else {
            format!("{agent} · {trigger_text}")
        }
    }

    fn body(trigger: HandoffTrigger, context: &HandoffContext) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(proj) = context
            .project
            .as_ref()
            .map(|p| p.name.trim())
            .filter(|s| !s.is_empty())
        {
            parts.push(proj.to_string());
        }
        if let Some(sess) = context.session.as_ref() {
            let agent = match sess.agent_type {
                AgentType::Antigravity => "Antigravity",
                AgentType::Codex => "Codex",
            };
            if let Some(host) = sess
                .ssh_host
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                parts.push(format!("{agent} (SSH: {host})"));
            } else {
                parts.push(agent.to_string());
            }
            let lbl = sess.label.trim();
            let task_title = context
                .task
                .as_ref()
                .map(|t| t.title.trim())
                .unwrap_or("");
            if !lbl.is_empty() && lbl != task_title {
                parts.push(format!("会话「{lbl}」"));
            }
        }

        let summary = match trigger {
            HandoffTrigger::OnWaitingInput => "需要你审批、授权或补充输入",
            HandoffTrigger::OnSessionFailed => "执行出错中断，需要查看处理",
            HandoffTrigger::OnAllSessionsDone => "全部关联会话已完成，可以验收",
            HandoffTrigger::OnTurnDone => "本轮执行已结束",
        };

        let header = if parts.is_empty() {
            summary.to_string()
        } else {
            format!("{} — {}", parts.join(" · "), summary)
        };

        if let Some(hint) = context
            .session
            .as_ref()
            .map(|s| s.last_hint.trim())
            .filter(|h| !h.is_empty())
        {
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
            if hint != task_title && hint != sess_label {
                return format!("{header}\n{hint}");
            }
        }
        header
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
