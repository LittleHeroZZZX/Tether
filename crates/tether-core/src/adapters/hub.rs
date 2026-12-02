use crate::adapters::antigravity::AntigravityAdapter;
use crate::adapters::codex::CodexAdapter;
use crate::adapters::codex_hooks::{CodexHooksInstallResult, CodexHooksInstallerError};
use crate::adapters::types::*;
use crate::domain::{AgentSession, AgentType, Timestamp, WorkspaceTarget};

pub struct AdapterHub {
    pub antigravity: AntigravityAdapter,
    pub codex: CodexAdapter,
}

impl Default for AdapterHub {
    fn default() -> Self {
        Self::new(AntigravityAdapter::default(), CodexAdapter::default())
    }
}

impl AdapterHub {
    pub fn new(antigravity: AntigravityAdapter, codex: CodexAdapter) -> Self {
        Self { antigravity, codex }
    }

    pub async fn discover_targets(
        &self,
        agent_type: Option<AgentType>,
    ) -> (Vec<DiscoveredTarget>, Vec<AdapterDiscoveryWarning>) {
        match agent_type {
            Some(AgentType::Antigravity) => self.antigravity.discover_targets().await,
            Some(AgentType::Codex) => self.codex.discover_targets().await,
            None => {
                let (ag, cx) =
                    tokio::join!(self.antigravity.discover_targets(), self.codex.discover_targets());
                let mut targets = ag.0;
                targets.extend(cx.0);
                let mut warnings = ag.1;
                warnings.extend(cx.1);
                (targets, warnings)
            }
        }
    }

    pub async fn discover_wild_sessions(
        &self,
        agent_type: Option<AgentType>,
    ) -> (Vec<WildSession>, Vec<AdapterDiscoveryWarning>) {
        match agent_type {
            Some(AgentType::Antigravity) => self.antigravity.discover_wild_sessions().await,
            Some(AgentType::Codex) => self.codex.discover_wild_sessions().await,
            None => {
                let (ag, cx) = tokio::join!(
                    self.antigravity.discover_wild_sessions(),
                    self.codex.discover_wild_sessions()
                );
                let mut sessions = ag.0;
                sessions.extend(cx.0);
                sessions.sort_by_key(|a| std::cmp::Reverse(a.last_active_at));
                let mut warnings = ag.1;
                warnings.extend(cx.1);
                (sessions, warnings)
            }
        }
    }

    pub async fn dispatch_session(
        &self,
        request: &SessionDispatchRequest,
    ) -> Result<SessionDispatchResult, AdapterError> {
        match request.target.agent_type {
            AgentType::Antigravity => self.antigravity.dispatch_session(request).await,
            AgentType::Codex => self.codex.dispatch_session(request).await,
        }
    }

    pub async fn focus_session(
        &self,
        session: &AgentSession,
        target: Option<&WorkspaceTarget>,
    ) -> bool {
        match session.agent_type {
            AgentType::Antigravity => self.antigravity.focus_session(session, target).await,
            AgentType::Codex => self.codex.focus_session(session, target).await,
        }
    }

    pub fn install_codex_hooks(
        &self,
        hooks_path: Option<&str>,
        tether_binary_path: Option<&str>,
        now: Timestamp,
    ) -> Result<CodexHooksInstallResult, CodexHooksInstallerError> {
        self.codex.install_hooks(hooks_path, tether_binary_path, now)
    }
}
