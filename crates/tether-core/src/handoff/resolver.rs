use crate::domain::*;
use crate::handoff::url_extractor::UrlExtractor;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HandoffEnvironment {
    pub is_dnd_active: bool,
    pub is_target_app_frontmost: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandoffContext {
    pub project: Option<Project>,
    pub task: Option<TodoTask>,
    pub session: Option<AgentSession>,
    pub sibling_sessions: Vec<AgentSession>,
    pub environment: HandoffEnvironment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedHandoffPlan {
    pub trigger: HandoffTrigger,
    pub winning_rule: Option<HandoffRule>,
    pub is_suppressed_by_rule_disabled: bool,
    pub degraded_to_silent: bool,
    pub effective_actions: Vec<HandoffAction>,
    pub auto_open_urls: Vec<String>,
    pub click_to_open_urls: Vec<String>,
}

impl ResolvedHandoffPlan {
    pub fn empty(trigger: HandoffTrigger) -> Self {
        Self {
            trigger,
            winning_rule: None,
            is_suppressed_by_rule_disabled: false,
            degraded_to_silent: false,
            effective_actions: Vec::new(),
            auto_open_urls: Vec::new(),
            click_to_open_urls: Vec::new(),
        }
    }
}

pub struct HandoffResolver;

impl HandoffResolver {
    /// Resolves effective actions & merged URLs for a trigger across
    /// `session > task > project > global` scopes.
    pub fn resolve(
        trigger: HandoffTrigger,
        context: &HandoffContext,
        rules: &[HandoffRule],
    ) -> ResolvedHandoffPlan {
        // Ignored sessions never fire handoffs.
        if context.session.as_ref().is_some_and(|s| s.ignored) {
            return ResolvedHandoffPlan::empty(trigger);
        }

        let sibling_urls: Vec<String> = if trigger == HandoffTrigger::OnAllSessionsDone {
            context
                .sibling_sessions
                .iter()
                .filter(|s| !s.ignored)
                .flat_map(|s| s.extracted_urls.iter().cloned())
                .collect()
        } else {
            Vec::new()
        };

        let proj_urls: &[String] = context
            .project
            .as_ref()
            .map(|p| p.post_actions.urls.as_slice())
            .unwrap_or(&[]);
        let task_urls: &[String] = context
            .task
            .as_ref()
            .map(|t| t.post_actions.urls.as_slice())
            .unwrap_or(&[]);
        let sess_urls: &[String] = context
            .session
            .as_ref()
            .map(|s| s.extracted_urls.as_slice())
            .unwrap_or(&[]);

        let merged_urls = UrlExtractor::merge_and_deduplicate(&[
            proj_urls,
            task_urls,
            sess_urls,
            &sibling_urls,
        ]);

        let project_scope_id = context
            .task
            .as_ref()
            .and_then(|t| t.project_id.as_deref())
            .or_else(|| context.project.as_ref().map(|p| p.id.as_str()));

        let lookup_chain: [(HandoffScope, Option<&str>); 4] = [
            (HandoffScope::Session, context.session.as_ref().map(|s| s.id.as_str())),
            (HandoffScope::Task, context.task.as_ref().map(|t| t.id.as_str())),
            (HandoffScope::Project, project_scope_id),
            (HandoffScope::Global, None),
        ];

        let mut matched_rule: Option<HandoffRule> = None;
        for (scope, target_id) in lookup_chain {
            if scope != HandoffScope::Global && target_id.is_none_or(str::is_empty) {
                continue;
            }
            let candidates: Vec<&HandoffRule> = rules
                .iter()
                .filter(|r| {
                    r.trigger_event == trigger
                        && r.scope == scope
                        && if scope == HandoffScope::Global {
                            r.scope_id.is_none()
                        } else {
                            r.scope_id.as_deref() == target_id
                        }
                })
                .collect();

            if !candidates.is_empty() {
                matched_rule = candidates
                    .into_iter()
                    .max_by(|lhs, rhs| {
                        lhs.enabled
                            .cmp(&rhs.enabled)
                            .then_with(|| lhs.updated_at.cmp(&rhs.updated_at))
                    })
                    .cloned();
                break;
            }
        }

        let Some(winning_rule) = matched_rule else {
            return ResolvedHandoffPlan {
                trigger,
                winning_rule: None,
                is_suppressed_by_rule_disabled: false,
                degraded_to_silent: false,
                effective_actions: Vec::new(),
                auto_open_urls: Vec::new(),
                click_to_open_urls: merged_urls,
            };
        };

        // Narrower disabled rule suppresses inherited broader rules.
        if !winning_rule.enabled {
            return ResolvedHandoffPlan {
                trigger,
                winning_rule: Some(winning_rule),
                is_suppressed_by_rule_disabled: true,
                degraded_to_silent: false,
                effective_actions: Vec::new(),
                auto_open_urls: Vec::new(),
                click_to_open_urls: merged_urls,
            };
        }

        let dnd_degraded = winning_rule.conditions.dnd_respect && context.environment.is_dnd_active;
        let fg_degraded =
            winning_rule.conditions.only_background && context.environment.is_target_app_frontmost;
        let degraded_to_silent = dnd_degraded || fg_degraded;

        let mut effective_actions = Vec::new();
        let mut wants_fixed_auto_open = false;
        let mut wants_extracted_auto_open = false;

        for action in &winning_rule.actions {
            match *action {
                HandoffAction::Notify { mode, sound } => {
                    if degraded_to_silent {
                        effective_actions.push(HandoffAction::Notify {
                            mode: NotifyMode::Silent,
                            sound: false,
                        });
                    } else {
                        effective_actions.push(HandoffAction::Notify { mode, sound });
                    }
                }
                HandoffAction::FocusSession => {
                    if !degraded_to_silent {
                        effective_actions.push(HandoffAction::FocusSession);
                    }
                }
                HandoffAction::OpenUrl => {
                    if degraded_to_silent {
                        effective_actions.push(HandoffAction::OpenExtractedUrl {
                            trigger_mode: UrlTriggerMode::ClickToOpen,
                        });
                    } else {
                        effective_actions.push(HandoffAction::OpenUrl);
                        wants_fixed_auto_open = true;
                    }
                }
                HandoffAction::OpenExtractedUrl { trigger_mode } => {
                    if degraded_to_silent {
                        effective_actions.push(HandoffAction::OpenExtractedUrl {
                            trigger_mode: UrlTriggerMode::ClickToOpen,
                        });
                    } else {
                        effective_actions.push(HandoffAction::OpenExtractedUrl { trigger_mode });
                        if trigger_mode == UrlTriggerMode::AutoOpen {
                            wants_extracted_auto_open = true;
                        }
                    }
                }
            }
        }

        let mut auto_open_candidates: Vec<&[String]> = Vec::new();
        if !degraded_to_silent {
            if wants_fixed_auto_open {
                if context.project.as_ref().is_some_and(|p| p.post_actions.auto_open) {
                    auto_open_candidates.push(proj_urls);
                }
                if context.task.as_ref().is_some_and(|t| t.post_actions.auto_open) {
                    auto_open_candidates.push(task_urls);
                }
            }
            if wants_extracted_auto_open {
                auto_open_candidates.push(sess_urls);
                if !sibling_urls.is_empty() {
                    auto_open_candidates.push(&sibling_urls);
                }
            }
        }

        let auto_open_urls = UrlExtractor::merge_and_deduplicate(&auto_open_candidates);

        ResolvedHandoffPlan {
            trigger,
            winning_rule: Some(winning_rule),
            is_suppressed_by_rule_disabled: false,
            degraded_to_silent,
            effective_actions,
            auto_open_urls,
            click_to_open_urls: merged_urls,
        }
    }
}
