export type AgentType = 'antigravity' | 'codex';
export type EnvironmentMode = 'local' | 'client_ssh';
export type TaskPriority = 'p0' | 'p1' | 'p2' | 'p3';
export type TaskStatus = 'backlog' | 'in_progress' | 'attention' | 'blocked' | 'in_review' | 'done' | 'archived';
export type SessionState = 'queued' | 'running' | 'waiting_input' | 'blocked' | 'turn_done' | 'failed' | 'closed';
export type HandoffScope = 'global' | 'project' | 'task' | 'session';
export type HandoffTrigger = 'on_waiting_input' | 'on_turn_done' | 'on_all_sessions_done' | 'on_session_failed';
export type NotifyMode = 'silent' | 'banner' | 'persistent';
export type UrlTriggerMode = 'auto_open' | 'click_to_open';
export type AppLanguage = 'en' | 'zh-Hans';
export type AppAppearance = 'system' | 'light' | 'dark';
export type TaskViewMode = 'list' | 'board';
export type TaskSortOption = 'priority' | 'updatedAt' | 'createdAt' | 'dueDate' | 'title';
export type SortDirection = 'asc' | 'desc';
export type ProjectSortOption = 'recent' | 'activeCount' | 'attentionFirst' | 'name';
export type WildSessionSortOption = 'recent' | 'state' | 'title' | 'workspace';
export interface TaskQuickFilters {
  hasSession: boolean;
  hasSubtasks: boolean;
  hasDueDate: boolean;
}
export type SurfaceMode = 'main' | 'popover' | 'quickadd';
export type NavSection = 'tasks' | 'wildSessions' | 'settings';
export const INBOX_PROJECT_KEY = '__inbox__';
export type ProjectScope =
  | { kind: 'all' }
  | { kind: 'inbox' }
  | { kind: 'project'; projectId: string };
export type StatusFilter = 'all' | 'attention' | 'in_progress' | 'blocked' | 'in_review' | 'backlog' | 'done' | 'archived';
export type SettingsTab = 'general' | 'targets' | 'reminders' | 'rules' | 'hooks';

export type RemindersAuthStatus = 'authorized' | 'not_determined' | 'denied' | 'restricted' | 'unsupported';

export interface ReminderListInfo {
  id: string;
  title: string;
  color: string;
}

export interface RemindersProjectMapping {
  project_id: string;
  reminder_list_id: string;
  reminder_list_name: string;
  enabled: boolean;
  last_synced_at?: string | null;
}

export interface RemindersSyncResult {
  synced_projects: number;
  pushed_to_reminders: number;
  pulled_from_reminders: number;
  status_synced_to_reminders: number;
  status_synced_from_reminders: number;
  errors: string[];
  synced_at: string;
}

export interface RemindersStateSnapshot {
  auth_status: RemindersAuthStatus;
  lists: ReminderListInfo[];
  mappings: RemindersProjectMapping[];
  last_sync_result?: RemindersSyncResult | null;
  is_syncing: boolean;
}

export interface PostActions {
  urls: string[];
  auto_open: boolean;
}

export interface ChecklistItem {
  id: string;
  text: string;
  done: boolean;
}

export interface Project {
  id: string;
  name: string;
  color_or_icon: string;
  default_target_id?: string | null;
  pinned: boolean;
  post_actions: PostActions;
  created_at: string;
  updated_at: string;
}

export interface WorkspaceTarget {
  id: string;
  project_id: string;
  label: string;
  agent_type: AgentType;
  environment_mode: EnvironmentMode;
  ssh_host?: string | null;
  agent_project_id?: string | null;
  environment_id?: string | null;
  workspace_path: string;
  created_at: string;
  updated_at: string;
}

export interface TodoTask {
  id: string;
  project_id?: string | null;
  parent_task_id?: string | null;
  title: string;
  description: string;
  milestones: string;
  milestones_updated_at?: string | null;
  status: TaskStatus;
  priority: TaskPriority;
  tags: string[];
  due_at?: string | null;
  checklist: ChecklistItem[];
  post_actions: PostActions;
  created_at: string;
  updated_at: string;
  completed_at?: string | null;
  archived_at?: string | null;
}

export interface TaskSessionBinding {
  task_id: string;
  session_id: string;
  state_override?: SessionState | null;
  hint_override?: string | null;
  ignored: boolean;
  created_at: string;
  updated_at: string;
}

export interface AgentSession {
  id: string;
  task_id?: string | null;
  task_ids?: string[];
  task_bindings?: TaskSessionBinding[];
  target_id?: string | null;
  agent_type: AgentType;
  external_session_id: string;
  label: string;
  state: SessionState;
  ignored: boolean;
  extracted_urls: string[];
  last_hint: string;
  environment_mode?: EnvironmentMode | null;
  ssh_host?: string | null;
  workspace_path?: string | null;
  environment_id?: string | null;
  last_active_at: string;
  created_at: string;
  updated_at: string;
}

export function sessionBoundTaskIds(session: AgentSession): string[] {
  if (session.task_ids && session.task_ids.length > 0) return session.task_ids;
  if (session.task_bindings && session.task_bindings.length > 0) {
    return session.task_bindings.map((b) => b.task_id);
  }
  return session.task_id ? [session.task_id] : [];
}

export function isSessionBoundToTask(session: AgentSession, taskId: string): boolean {
  return sessionBoundTaskIds(session).includes(taskId);
}

export function sessionStateForTask(session: AgentSession, taskId: string): SessionState {
  const binding = session.task_bindings?.find((b) => b.task_id === taskId);
  return binding?.state_override ?? session.state;
}

export function sessionHintForTask(session: AgentSession, taskId: string): string {
  const binding = session.task_bindings?.find((b) => b.task_id === taskId);
  if (binding?.hint_override && binding.hint_override.trim()) {
    return binding.hint_override;
  }
  return session.last_hint;
}

export function isSessionIgnoredForTask(session: AgentSession, taskId: string): boolean {
  const binding = session.task_bindings?.find((b) => b.task_id === taskId);
  return binding ? binding.ignored : session.ignored;
}

export function sessionHasIndependentOverride(session: AgentSession, taskId: string): boolean {
  const binding = session.task_bindings?.find((b) => b.task_id === taskId);
  return Boolean(binding?.state_override);
}

export interface HandoffConditions {
  dnd_respect: boolean;
  only_background: boolean;
}

export type HandoffAction =
  | { type: 'notify'; mode: NotifyMode; sound: boolean }
  | { type: 'focus_session' }
  | { type: 'open_url' }
  | { type: 'open_extracted_url'; trigger_mode: UrlTriggerMode };

export interface HandoffRule {
  id: string;
  scope: HandoffScope;
  scope_id?: string | null;
  trigger_event: HandoffTrigger;
  conditions: HandoffConditions;
  actions: HandoffAction[];
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface HubCounts {
  attention: number;
  running: number;
  blocked?: number;
  in_review: number;
}

export interface CodexHooksStatus {
  installed: boolean;
  hooks_path: string;
  configured_events: string[];
  missing_events: string[];
  mcp_config_path?: string | null;
  mcp_installed?: boolean | null;
  error_message?: string | null;
}

export type SshTunnelState = 'disconnected' | 'connecting' | 'connected' | 'reconnecting';

export interface RemoteHostIntegrationStatus {
  host: string;
  reachable: boolean;
  remote_home?: string | null;
  bridge_installed: boolean;
  bridge_version?: string | null;
  bridge_up_to_date: boolean;
  antigravity_hooks_installed: boolean;
  antigravity_hooks_missing: string[];
  antigravity_mcp_installed: boolean;
  codex_present: boolean;
  codex_hooks_installed: boolean;
  remote_socket_present: boolean;
  tunnel_state: SshTunnelState;
  tunnel_reconnect_attempts: number;
  tunnel_last_error?: string | null;
  error_message?: string | null;
}

export interface CodexHooksInstallResult {
  hooks_path: string;
  backup_path?: string | null;
  installed_events: string[];
}

export interface AdapterWarning {
  agent_type: string;
  message: string;
}

export interface DiscoveredTarget {
  agent_type: AgentType;
  project_name: string;
  label: string;
  environment_mode: EnvironmentMode;
  ssh_host?: string | null;
  agent_project_id?: string | null;
  environment_id?: string | null;
  workspace_path: string;
}

export type SidebarDestination =
  | { kind: 'all' }
  | { kind: 'attention' }
  | { kind: 'inProgress' }
  | { kind: 'blocked' }
  | { kind: 'inReview' }
  | { kind: 'backlog' }
  | { kind: 'done' }
  | { kind: 'archived' }
  | { kind: 'inbox' }
  | { kind: 'project'; projectId: string }
  | { kind: 'wildSessions' }
  | { kind: 'settings' };

export interface ShortcutConfig {
  quick_add: string;
  show_app: string;
  new_task: string;
  search: string;
}

export interface ShortcutUpdateResult {
  ok: boolean;
  error?: string | null;
  state?: AppStatePayload;
}

export interface AppStatePayload {
  counts: HubCounts;
  projects: Project[];
  targets: WorkspaceTarget[];
  tasks: TodoTask[];
  sessions: AgentSession[];
  wild_sessions: AgentSession[];
  rules: HandoffRule[];
  language: AppLanguage;
  appearance: AppAppearance;
  effective_theme: 'light' | 'dark';
  selected_destination?: SidebarDestination;
  selected_task_id?: string | null;
  codex_hooks_status?: CodexHooksStatus | null;
  last_hooks_install_result?: CodexHooksInstallResult | null;
  antigravity_hooks_status?: CodexHooksStatus | null;
  last_antigravity_hooks_install_result?: CodexHooksInstallResult | null;
  last_import_summary?: string | null;
  last_import_warnings: AdapterWarning[];
  ipc_warning_message?: string | null;
  error_message?: string | null;
  is_refreshing_wild_sessions: boolean;
  is_importing_targets: boolean;
  onboarding_completed?: boolean;
  accessibility_trusted?: boolean;
  reminders?: RemindersStateSnapshot;
  remote_hosts?: RemoteHostIntegrationStatus[];
  is_inspecting_remote_hosts?: boolean;
  installing_remote_host?: string | null;
  notification_auth_status?: 'authorized' | 'provisional' | 'not_determined' | 'denied' | 'unsupported';
  ai_notification_summary?: boolean;
  shortcuts?: ShortcutConfig;
  app_version?: string;
  platform?: 'macos' | 'windows' | 'linux';
}

export interface UpdateCheckResult {
  current_version: string;
  available: boolean;
  version?: string | null;
  date?: string | null;
  body?: string | null;
  error?: string | null;
}

export interface UpdateProgressEvent {
  phase: 'downloading' | 'installing' | 'restarting';
  downloaded?: number;
  total?: number | null;
}
