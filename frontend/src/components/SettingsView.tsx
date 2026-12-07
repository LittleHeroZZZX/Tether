import React, { useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import {
  AlertTriangle,
  BellRing,
  Check,
  CheckCircle2,
  ChevronDown,
  Download,
  FolderGit2,
  Globe,
  Keyboard,
  ListChecks,
  Loader2,
  Monitor,
  Moon,
  Plug,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Server,
  Settings,
  ShieldCheck,
  Sparkles,
  Star,
  Sun,
  Terminal,
  Trash2,
  Unlink,
  X,
} from 'lucide-react';
import { isMacPlatform } from '../utils/platform';
import {
  captureShortcutFromKeyboardEvent,
  defaultShortcutConfig,
  formatShortcutDisplay,
} from '../utils/shortcuts';
import type {
  AgentType,
  AppAppearance,
  AppLanguage,
  AppStatePayload,
  DiscoveredTarget,
  EnvironmentMode,
  HandoffRule,
  HandoffScope,
  HandoffTrigger,
  NotifyMode,
  SettingsTab,
  ShortcutConfig,
  ShortcutUpdateResult,
  TaskStatus,
  UpdateCheckResult,
  UpdateProgressEvent,
} from '../types';
import { scopeLabel, statusLabel, t, triggerLabel } from '../i18n';
import { AgentBadge, EnvBadge, ProjectBadgeIcon, resolveProjectColor } from './Badges';
import { ALL_SIDEBAR_STATUS_ORDER, SIDEBAR_STATUS_CHIP_STYLE } from './Sidebar';
import { SearchableSelect } from './SearchableSelect';
import { tetherBridge } from '../bridge';
import { EASE_SWIFT, SPRING_PILL } from '../motion';
import {
  computeOneToOneRecommendations,
  sortReminderListsBySimilarity,
} from '../utils/similarity';

interface SettingsViewProps {
  state: AppStatePayload;
  initialTab?: SettingsTab;
  onChangeLanguage: (lang: AppLanguage) => void;
  onChangeAppearance: (app: AppAppearance) => void;
  sidebarStatuses: TaskStatus[];
  sidebarShowZero: boolean;
  onChangeSidebarStatuses: (next: TaskStatus[]) => void;
  onChangeSidebarShowZero: (next: boolean) => void;
  onUpdateShortcuts: (shortcuts: ShortcutConfig) => Promise<ShortcutUpdateResult>;
  onResetShortcuts: () => Promise<ShortcutUpdateResult>;
  onImportSelectedTargets: (targets: DiscoveredTarget[], intoProjectId?: string | null) => void;
  onOpenOnboarding: () => void;
  onUpsertTarget: (target: {
    project_id: string;
    label: string;
    agent_type: AgentType;
    environment_mode: EnvironmentMode;
    ssh_host?: string | null;
    workspace_path: string;
  }) => void;
  onDeleteTarget: (id: string) => void;
  onSetDefaultTarget: (projectId: string, targetId: string) => void;
  onUpsertRule: (rule: HandoffRule) => void;
  onDeleteRule: (id: string) => void;
  onRequestNotificationPermission: () => void;
  onCheckPermissions: () => void;
  onSendTestNotification: () => Promise<{ ok: boolean; auth_status?: string; error?: string | null }>;
  onToggleAiNotificationSummary: (enabled: boolean) => void;
  onRefreshHooks: () => void;
  onInstallHooks: () => void;
  onRefreshAntigravityHooks: () => void;
  onInstallAntigravityHooks: () => void;
  onInspectRemoteHosts: () => void;
  onInstallRemoteHost: (host: string) => void;
  onReconnectRemoteTunnel: (host: string) => void;
  onRemindersRequestAccess: () => void;
  onRemindersRefreshLists: () => void;
  onRemindersSetMapping: (params: {
    projectId: string;
    reminderListId: string;
    reminderListName: string;
    enabled: boolean;
  }) => void;
  onRemindersCreateListAndMap: (projectId: string, listName: string) => void;
  onRemindersRemoveMapping: (projectId: string) => void;
  onRemindersSyncNow: (projectId?: string | null) => void;
  updateCheckResult?: UpdateCheckResult | null;
  isCheckingUpdate?: boolean;
  isInstallingUpdate?: boolean;
  updateProgress?: UpdateProgressEvent | null;
  onCheckForUpdates?: () => void;
  onInstallUpdate?: () => void;
}

function formatShortTime(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

export const SettingsView: React.FC<SettingsViewProps> = ({
  state,
  initialTab = 'general',
  onChangeLanguage,
  onChangeAppearance,
  sidebarStatuses,
  sidebarShowZero,
  onChangeSidebarStatuses,
  onChangeSidebarShowZero,
  onUpdateShortcuts,
  onResetShortcuts,
  onImportSelectedTargets,
  onOpenOnboarding,
  onUpsertTarget,
  onDeleteTarget,
  onSetDefaultTarget,
  onUpsertRule,
  onDeleteRule,
  onRequestNotificationPermission,
  onCheckPermissions,
  onSendTestNotification,
  onToggleAiNotificationSummary,
  onRefreshHooks,
  onInstallHooks,
  onRefreshAntigravityHooks,
  onInstallAntigravityHooks,
  onInspectRemoteHosts,
  onInstallRemoteHost,
  onReconnectRemoteTunnel,
  onRemindersRequestAccess,
  onRemindersRefreshLists,
  onRemindersSetMapping,
  onRemindersCreateListAndMap,
  onRemindersRemoveMapping,
  onRemindersSyncNow,
  updateCheckResult,
  isCheckingUpdate,
  isInstallingUpdate,
  updateProgress,
  onCheckForUpdates,
  onInstallUpdate,
}) => {
  const lang = state.language;
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const inspectedRemoteOnMountRef = useRef(false);
  const checkedNotifOnRulesRef = useRef(false);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  useEffect(() => {
    if (tab === 'hooks' && !inspectedRemoteOnMountRef.current) {
      inspectedRemoteOnMountRef.current = true;
      onInspectRemoteHosts();
    }
    if (tab === 'rules' && !checkedNotifOnRulesRef.current) {
      checkedNotifOnRulesRef.current = true;
      onCheckPermissions();
    } else if (tab !== 'rules') {
      checkedNotifOnRulesRef.current = false;
    }
  }, [tab, onInspectRemoteHosts, onCheckPermissions]);

  // Selective target scan preview
  const [scannedTargets, setScannedTargets] = useState<DiscoveredTarget[] | null>(null);
  const [isScanningPreview, setIsScanningPreview] = useState(false);
  const [selectedScanKeys, setSelectedScanKeys] = useState<Set<string>>(new Set());
  const [scanQuery, setScanQuery] = useState('');
  const [scanIntoProjectId, setScanIntoProjectId] = useState('');

  // Target creation form
  const [showAddTarget, setShowAddTarget] = useState(false);
  const [tProjectId, setTProjectId] = useState(state.projects[0]?.id ?? '');
  const [tLabel, setTLabel] = useState('');
  const [tAgent, setTAgent] = useState<AgentType>('antigravity');
  const [tMode, setTMode] = useState<EnvironmentMode>('local');
  const [tSshHost, setTSshHost] = useState('');
  const [tPath, setTPath] = useState('');

  // Rule creation form
  const [showAddRule, setShowAddRule] = useState(false);
  const [rScope, setRScope] = useState<HandoffScope>('global');
  const [rScopeId, setRScopeId] = useState('');
  const [rTrigger, setRTrigger] = useState<HandoffTrigger>('on_waiting_input');
  const [rNotifyMode, setRNotifyMode] = useState<NotifyMode>('persistent');
  const [rSound, setRSound] = useState(true);
  const [rAutoOpen, setRAutoOpen] = useState(false);
  const [rDnd, setRDnd] = useState(false);
  const [rBgOnly, setRBgOnly] = useState(false);

  // Filter & sort states for Targets, Reminders, and Rules tabs
  const [targetQuery, setTargetQuery] = useState('');
  const [targetAgentFilter, setTargetAgentFilter] = useState<'all' | AgentType>('all');
  const [targetEnvFilter, setTargetEnvFilter] = useState<'all' | 'local' | 'ssh'>('all');
  const [targetSort, setTargetSort] = useState<'project' | 'recent' | 'agent'>('project');

  const [reminderQuery, setReminderQuery] = useState('');
  const [reminderBindFilter, setReminderBindFilter] = useState<'all' | 'linked' | 'unlinked'>('all');
  const [reminderSort, setReminderSort] = useState<'recent' | 'name' | 'linked'>('recent');

  const [ruleScopeFilter, setRuleScopeFilter] = useState<'all' | HandoffScope>('all');
  const [ruleEnabledOnly, setRuleEnabledOnly] = useState(false);
  const [isSendingTestNotif, setIsSendingTestNotif] = useState(false);
  const [testNotifFeedback, setTestNotifFeedback] = useState<{ ok: boolean; message: string } | null>(null);
  const [recordingShortcut, setRecordingShortcut] = useState<keyof ShortcutConfig | null>(null);
  const [shortcutFeedback, setShortcutFeedback] = useState<string | null>(null);
  const [isSavingShortcut, setIsSavingShortcut] = useState(false);

  const effectiveShortcuts = useMemo(
    () => state.shortcuts ?? defaultShortcutConfig(state.platform),
    [state.shortcuts, state.platform]
  );

  useEffect(() => {
    if (!recordingShortcut) {
      delete document.body.dataset.recordingShortcut;
      return;
    }
    document.body.dataset.recordingShortcut = 'true';

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const captured = captureShortcutFromKeyboardEvent(e);
      if (captured.status === 'ignore') return;
      if (captured.status === 'cancel') {
        setRecordingShortcut(null);
        setShortcutFeedback(null);
        return;
      }
      if (captured.status === 'invalid') {
        setShortcutFeedback(
          captured.reason === 'need_modifier'
            ? t(lang, 'settings.shortcut.need_modifier')
            : t(lang, 'settings.shortcut.unsupported')
        );
        return;
      }

      const key = recordingShortcut;
      const peerKey: keyof ShortcutConfig =
        key === 'quick_add'
          ? 'show_app'
          : key === 'show_app'
            ? 'quick_add'
            : key === 'new_task'
              ? 'search'
              : 'new_task';
      if (
        effectiveShortcuts[peerKey] &&
        effectiveShortcuts[peerKey].toLowerCase() === captured.shortcut.toLowerCase()
      ) {
        setShortcutFeedback(t(lang, 'settings.shortcut.duplicate'));
        return;
      }

      const next: ShortcutConfig = {
        ...effectiveShortcuts,
        [key]: captured.shortcut,
      };
      setRecordingShortcut(null);
      setShortcutFeedback(null);
      setIsSavingShortcut(true);
      void onUpdateShortcuts(next)
        .then((res) => {
          if (!res.ok && res.error) {
            setShortcutFeedback(res.error);
          }
        })
        .finally(() => setIsSavingShortcut(false));
    };

    const onBlur = () => {
      setRecordingShortcut(null);
    };

    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('blur', onBlur);
    return () => {
      delete document.body.dataset.recordingShortcut;
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('blur', onBlur);
    };
  }, [recordingShortcut, effectiveShortcuts, lang, onUpdateShortcuts]);

  const projectLastActivity = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of state.projects) {
      map.set(p.id, p.updated_at || p.created_at || '');
    }
    for (const tk of state.tasks) {
      if (!tk.project_id) continue;
      const cur = map.get(tk.project_id) ?? '';
      if (tk.updated_at && tk.updated_at > cur) {
        map.set(tk.project_id, tk.updated_at);
      }
    }
    return map;
  }, [state.projects, state.tasks]);

  useEffect(() => {
    if (tab === 'hooks') {
      if (!state.codex_hooks_status) onRefreshHooks();
      if (!state.antigravity_hooks_status) onRefreshAntigravityHooks();
    }
  }, [tab, state.codex_hooks_status, state.antigravity_hooks_status, onRefreshHooks, onRefreshAntigravityHooks]);

  const isMac = isMacPlatform(state.platform);

  useEffect(() => {
    if (!isMac && tab === 'reminders') {
      setTab('general');
    }
  }, [isMac, tab]);

  const tabs: Array<{ id: SettingsTab; label: string; icon: React.ReactNode }> = [
    { id: 'general', label: t(lang, 'settings.tab.general'), icon: <Settings className="h-3.5 w-3.5" /> },
    { id: 'targets', label: t(lang, 'settings.tab.targets'), icon: <FolderGit2 className="h-3.5 w-3.5" /> },
    ...(isMac
      ? [{ id: 'reminders' as SettingsTab, label: t(lang, 'settings.tab.reminders'), icon: <ListChecks className="h-3.5 w-3.5" /> }]
      : []),
    { id: 'rules', label: t(lang, 'settings.tab.rules'), icon: <BellRing className="h-3.5 w-3.5" /> },
    { id: 'hooks', label: t(lang, 'settings.tab.hooks'), icon: <Terminal className="h-3.5 w-3.5" /> },
  ];

  const reminders = state.reminders ?? {
    auth_status: 'not_determined' as const,
    lists: [],
    mappings: [],
    last_sync_result: null,
    is_syncing: false,
  };
  const mappingByProject = new Map(reminders.mappings.map((m) => [m.project_id, m]));

  return (
    <section className="flex h-full min-w-0 flex-1 flex-col bg-[var(--bg-canvas)]">
      {/* Header */}
      <header
        onMouseDown={(e) => {
          if (!isMac) return;
          if ((e.target as HTMLElement).closest('button')) return;
          void tetherBridge.startWindowDrag();
        }}
        className="flex h-[48px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4"
      >
        <h1 className="shrink-0 text-[14.5px] font-semibold tracking-tight text-[var(--text-primary)]">
          {t(lang, 'settings.title')}
        </h1>

        <div className="flex min-w-0 items-center overflow-x-auto rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5">
          {tabs.map((item) => {
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`relative inline-flex shrink-0 items-center gap-1 rounded-lg px-2.5 py-1 text-[11.5px] font-medium transition ${
                  active ? 'font-semibold text-[var(--accent-fg)]' : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {active && (
                  <motion.span
                    layoutId="settings-tab-pill"
                    transition={SPRING_PILL}
                    className="absolute inset-0 rounded-lg bg-[var(--bg-surface)] shadow-2xs ring-1 ring-[var(--border-subtle)]"
                  />
                )}
                <span className="relative z-10 flex items-center gap-1">
                  {item.icon}
                  {item.label}
                </span>
              </button>
            );
          })}
        </div>
      </header>

      {/* Content */}
      <div className="flex-1 overflow-y-auto p-6">
        <AnimatePresence mode="wait">
          <motion.div
            key={tab}
            initial={{ opacity: 0, y: 6 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={{ duration: 0.16, ease: EASE_SWIFT }}
            className="mx-auto max-w-[780px] space-y-5"
          >
          {tab === 'general' && (
            <>
              {/* Language Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5">
                <div className="flex items-start justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-[var(--bg-elevated)] text-[var(--text-primary)] border border-[var(--border-subtle)]">
                      <Globe className="h-4.5 w-4.5" />
                    </div>
                    <div>
                      <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.language')}
                      </h2>
                      <p className="mt-0.5 text-[12.5px] text-[var(--text-muted)]">
                        {t(lang, 'settings.language_desc')}
                      </p>
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-1 text-[12.5px] font-medium">
                    <button
                      type="button"
                      onClick={() => onChangeLanguage('zh-Hans')}
                      className={`rounded-lg px-3 py-1 transition ${
                        lang === 'zh-Hans'
                          ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                          : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                      }`}
                    >
                      简体中文
                    </button>
                    <button
                      type="button"
                      onClick={() => onChangeLanguage('en')}
                      className={`rounded-lg px-3 py-1 transition ${
                        lang === 'en'
                          ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                          : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                      }`}
                    >
                      English
                    </button>
                  </div>
                </div>
              </div>

              {/* Appearance Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5">
                <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">{t(lang, 'settings.theme')}</h2>
                <p className="mt-0.5 text-[12.5px] text-[var(--text-muted)]">{t(lang, 'settings.theme_desc')}</p>
                <div className="mt-4 grid grid-cols-3 gap-3">
                  {(
                    [
                      { id: 'dark', icon: <Moon className="h-4 w-4 text-[var(--text-primary)]" />, preview: 'bg-[#111113] border-zinc-700' },
                      { id: 'light', icon: <Sun className="h-4 w-4 text-amber-500" />, preview: 'bg-white border-slate-200' },
                      { id: 'system', icon: <Monitor className="h-4 w-4 text-slate-400" />, preview: 'bg-gradient-to-r from-[#111113] to-[#f7f7f5] border-slate-400/40' },
                    ] as const
                  ).map((opt) => (
                    <button
                      key={opt.id}
                      type="button"
                      onClick={() => onChangeAppearance(opt.id)}
                      className={`flex flex-col items-start rounded-xl border p-3 text-left transition ${
                        state.appearance === opt.id
                          ? 'border-[var(--border-strong)] bg-[var(--bg-surface)] ring-1 ring-[var(--border-strong)]'
                          : 'border-[var(--border-subtle)] bg-[var(--bg-elevated)] hover:border-[var(--border-strong)]'
                      }`}
                    >
                      <div className={`mb-2.5 h-10 w-full rounded-lg border ${opt.preview}`} />
                      <div className="flex items-center gap-1.5 text-[12.5px] font-semibold text-[var(--text-primary)]">
                        {opt.icon}
                        {t(lang, `settings.theme.${opt.id}`)}
                      </div>
                    </button>
                  ))}
                </div>
              </div>

              {/* Sidebar Project Status Counters Configuration */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5">
                <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                  {t(lang, 'settings.sidebar_counts.title')}
                </h2>
                <p className="mt-0.5 text-[12.5px] text-[var(--text-muted)]">
                  {t(lang, 'settings.sidebar_counts.desc')}
                </p>
                <div className="mt-3.5 flex flex-wrap gap-2">
                  {ALL_SIDEBAR_STATUS_ORDER.map((st, idx) => {
                    const enabled = sidebarStatuses.includes(st);
                    const toggle = () => {
                      if (enabled) {
                        onChangeSidebarStatuses(sidebarStatuses.filter((s) => s !== st));
                      } else {
                        onChangeSidebarStatuses(
                          ALL_SIDEBAR_STATUS_ORDER.filter(
                            (s) => s === st || sidebarStatuses.includes(s)
                          )
                        );
                      }
                    };
                    return (
                      <button
                        key={st}
                        type="button"
                        onClick={toggle}
                        className={`inline-flex items-center gap-2 rounded-xl border px-3 py-1.5 text-[12px] font-medium transition ${
                          enabled
                            ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--text-primary)]'
                            : 'border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-muted)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <span
                          className={`flex h-4 w-4 items-center justify-center rounded border transition ${
                            enabled
                              ? 'border-[var(--accent)] bg-[var(--accent)] text-white'
                              : 'border-[var(--border-strong)] bg-[var(--bg-surface)]'
                          }`}
                        >
                          {enabled && <Check className="h-3 w-3" />}
                        </span>
                        <span>{statusLabel(lang, st)}</span>
                        <span
                          className={`rounded px-1.5 py-[0.5px] font-mono text-[10.5px] font-semibold tabular-nums ${SIDEBAR_STATUS_CHIP_STYLE[st]}`}
                        >
                          {idx + 1}
                        </span>
                      </button>
                    );
                  })}
                </div>
                <label className="mt-3.5 inline-flex cursor-pointer items-center gap-2 text-[12px] text-[var(--text-secondary)]">
                  <input
                    type="checkbox"
                    checked={sidebarShowZero}
                    onChange={(e) => onChangeSidebarShowZero(e.target.checked)}
                    className="h-3.5 w-3.5 rounded accent-[var(--accent)]"
                  />
                  <span>{t(lang, 'settings.sidebar_counts.show_zero')}</span>
                </label>
              </div>

              {/* Shortcuts Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5">
                <div className="flex items-start justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <Keyboard className="h-4 w-4" />
                    </div>
                    <div>
                      <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.shortcuts')}
                      </h2>
                      <p className="mt-0.5 text-[12.5px] text-[var(--text-muted)]">
                        {t(lang, 'settings.shortcuts_desc')}
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={isSavingShortcut}
                    onClick={() => {
                      setRecordingShortcut(null);
                      setShortcutFeedback(null);
                      setIsSavingShortcut(true);
                      void onResetShortcuts()
                        .then((res) => {
                          if (!res.ok && res.error) setShortcutFeedback(res.error);
                        })
                        .finally(() => setIsSavingShortcut(false));
                    }}
                    className="inline-flex shrink-0 items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:opacity-50"
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    {t(lang, 'settings.shortcut.reset')}
                  </button>
                </div>

                {shortcutFeedback && (
                  <div className="mt-3 flex items-center justify-between gap-2 rounded-xl border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-[12px] text-amber-700 dark:text-amber-300">
                    <span>{shortcutFeedback}</span>
                    <button
                      type="button"
                      onClick={() => setShortcutFeedback(null)}
                      className="rounded p-0.5 hover:bg-amber-500/15"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </div>
                )}

                <div className="mt-3.5 divide-y divide-[var(--border-subtle)]">
                  {(
                    [
                      { key: 'quick_add' as const, label: t(lang, 'settings.shortcut.quick_add'), global: true },
                      { key: 'show_app' as const, label: t(lang, 'settings.shortcut.show_app'), global: true },
                      { key: 'new_task' as const, label: t(lang, 'settings.shortcut.new_task'), global: false },
                      { key: 'search' as const, label: t(lang, 'settings.shortcut.search'), global: false },
                    ] as const
                  ).map((item) => {
                    const rawVal = effectiveShortcuts[item.key] ?? '';
                    const formatted = formatShortcutDisplay(rawVal, state.platform);
                    const isRecording = recordingShortcut === item.key;
                    return (
                      <div key={item.key} className="flex items-center justify-between gap-3 py-2.5">
                        <div className="flex items-center gap-2 min-w-0">
                          <span className="text-[13px] text-[var(--text-secondary)]">{item.label}</span>
                          <span
                            className={`rounded-md px-1.5 py-0.5 text-[10px] font-medium ${
                              item.global
                                ? 'border border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                                : 'border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-muted)]'
                            }`}
                          >
                            {item.global
                              ? t(lang, 'settings.shortcut.scope_global')
                              : t(lang, 'settings.shortcut.scope_app')}
                          </span>
                        </div>
                        <div className="flex items-center gap-1.5 shrink-0">
                          <button
                            type="button"
                            disabled={isSavingShortcut}
                            onClick={() => {
                              setShortcutFeedback(null);
                              setRecordingShortcut(isRecording ? null : item.key);
                            }}
                            className={`min-w-[110px] rounded-lg border px-2.5 py-1 text-center font-mono text-[11.5px] transition ${
                              isRecording
                                ? 'border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent-fg)] ring-2 ring-[var(--ring-focus)] animate-pulse'
                                : formatted
                                  ? 'border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-primary)] hover:border-[var(--accent-border)]'
                                  : 'border-dashed border-[var(--border-strong)] bg-transparent text-[var(--text-muted)] hover:border-[var(--accent-border)] hover:text-[var(--text-primary)]'
                            }`}
                          >
                            {isRecording
                              ? t(lang, 'settings.shortcut.press_keys')
                              : formatted || t(lang, 'settings.shortcut.not_set')}
                          </button>
                          {rawVal && !isRecording && (
                            <button
                              type="button"
                              disabled={isSavingShortcut}
                              title={t(lang, 'settings.shortcut.clear')}
                              onClick={() => {
                                setShortcutFeedback(null);
                                setIsSavingShortcut(true);
                                void onUpdateShortcuts({
                                  ...effectiveShortcuts,
                                  [item.key]: '',
                                })
                                  .then((res) => {
                                    if (!res.ok && res.error) setShortcutFeedback(res.error);
                                  })
                                  .finally(() => setIsSavingShortcut(false));
                              }}
                              className="rounded-md p-1 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
                            >
                              <X className="h-3.5 w-3.5" />
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* Setup Guide Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5">
                <div className="flex items-center justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <Sparkles className="h-4 w-4" />
                    </div>
                    <div>
                      <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.onboarding.title')}
                      </h2>
                      <p className="mt-0.5 text-[12.5px] text-[var(--text-muted)]">
                        {t(lang, 'settings.onboarding.desc')}
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={onOpenOnboarding}
                    className="shrink-0 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)]"
                  >
                    {t(lang, 'settings.onboarding.open_btn')}
                  </button>
                </div>
              </div>

              {/* Software Update Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5">
                <div className="flex flex-wrap items-start justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <Download className="h-4 w-4" />
                    </div>
                    <div>
                      <div className="flex items-center gap-2">
                        <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                          {t(lang, 'settings.update.title')}
                        </h2>
                        <span className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-1.5 py-0.5 font-mono text-[11px] text-[var(--text-secondary)]">
                          v{state.app_version ?? '0.1.0'}
                        </span>
                      </div>
                      <p className="mt-0.5 text-[12.5px] text-[var(--text-muted)]">
                        {isInstallingUpdate
                          ? updateProgress?.phase === 'restarting'
                            ? t(lang, 'update.restarting')
                            : updateProgress?.phase === 'installing'
                              ? t(lang, 'update.installing')
                              : updateProgress?.total && updateProgress.total > 0
                                ? t(lang, 'update.downloading_pct', {
                                    pct: Math.min(
                                      100,
                                      Math.round(((updateProgress.downloaded ?? 0) / updateProgress.total) * 100)
                                    ),
                                  })
                                : t(lang, 'update.downloading')
                          : updateCheckResult?.available && updateCheckResult.version
                            ? t(lang, 'settings.update.available_desc', { version: updateCheckResult.version })
                            : updateCheckResult?.error
                              ? `${t(lang, 'settings.update.error_prefix')} ${updateCheckResult.error}`
                              : updateCheckResult
                                ? t(lang, 'settings.update.up_to_date')
                                : t(lang, 'settings.update.current_version', {
                                    version: state.app_version ?? '0.1.0',
                                  })}
                      </p>
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    <button
                      type="button"
                      onClick={() =>
                        void tetherBridge.openURL('https://github.com/LittleHeroZZZX/Tether/releases')
                      }
                      className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-2 text-[12px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                    >
                      {t(lang, 'settings.update.releases_link')}
                    </button>
                    {updateCheckResult?.available ? (
                      <button
                        type="button"
                        disabled={isInstallingUpdate}
                        onClick={onInstallUpdate}
                        className="inline-flex items-center gap-1.5 rounded-xl btn-primary px-3.5 py-2 text-[12px] font-medium disabled:opacity-60"
                      >
                        {isInstallingUpdate ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <Download className="h-3.5 w-3.5" />
                        )}
                        {t(lang, 'update.install_restart')}
                      </button>
                    ) : (
                      <button
                        type="button"
                        disabled={isCheckingUpdate || isInstallingUpdate}
                        onClick={onCheckForUpdates}
                        className="inline-flex items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-60"
                      >
                        {isCheckingUpdate ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <RefreshCw className="h-3.5 w-3.5" />
                        )}
                        {isCheckingUpdate
                          ? t(lang, 'settings.update.checking')
                          : t(lang, 'settings.update.check_btn')}
                      </button>
                    )}
                  </div>
                </div>
              </div>
            </>
          )}

          {tab === 'targets' && (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <button
                  type="button"
                  disabled={isScanningPreview}
                  onClick={async () => {
                    setIsScanningPreview(true);
                    try {
                      const res = await tetherBridge.discoverTargetsPreview();
                      setScannedTargets(res.targets ?? []);
                      setSelectedScanKeys(new Set());
                    } finally {
                      setIsScanningPreview(false);
                    }
                  }}
                  className="inline-flex items-center gap-2 rounded-xl btn-primary px-4 py-2 text-[13px] font-medium"
                >
                  <Download className={`h-4 w-4 ${isScanningPreview ? 'animate-bounce' : ''}`} />
                  {isScanningPreview ? t(lang, 'settings.targets.importing') : t(lang, 'settings.targets.scan_select')}
                </button>

                <button
                  type="button"
                  disabled={state.projects.length === 0}
                  onClick={() => {
                    setTProjectId(state.projects[0]?.id ?? '');
                    setShowAddTarget((v) => !v);
                  }}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)] disabled:opacity-40"
                >
                  <Plus className="h-3.5 w-3.5" />
                  {t(lang, 'settings.targets.add')}
                </button>
              </div>

              {scannedTargets !== null && (
                <div className="rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-4 space-y-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="relative min-w-[200px] flex-1">
                      <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]" />
                      <input
                        type="text"
                        value={scanQuery}
                        onChange={(e) => setScanQuery(e.target.value)}
                        placeholder={t(lang, 'onboarding.import.search')}
                        className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] pl-8 pr-3 text-[12px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
                      />
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <div className="w-[190px]">
                        <SearchableSelect
                          value={scanIntoProjectId}
                          placeholder={t(lang, 'settings.targets.auto_create_projects')}
                          searchPlaceholder={t(lang, 'select.search_project')}
                          emptyText={t(lang, 'select.no_matches')}
                          options={[
                            { value: '', label: t(lang, 'settings.targets.auto_create_projects') },
                            ...state.projects.map((p) => ({
                              value: p.id,
                              label: p.name,
                              dotColor: resolveProjectColor(p.color_or_icon),
                            })),
                          ]}
                          onChange={setScanIntoProjectId}
                        />
                      </div>
                      <button
                        type="button"
                        onClick={() => setSelectedScanKeys(new Set())}
                        className="rounded-lg border border-[var(--border-subtle)] px-2.5 py-1 text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      >
                        {t(lang, 'settings.targets.clear_all')}
                      </button>
                      <button
                        type="button"
                        disabled={selectedScanKeys.size === 0 || state.is_importing_targets}
                        onClick={() => {
                          const chosen = scannedTargets.filter((dt) =>
                            selectedScanKeys.has(
                              `${dt.agent_type}::${dt.environment_mode}::${dt.ssh_host ?? ''}::${dt.workspace_path}::${dt.project_name}`
                            )
                          );
                          onImportSelectedTargets(chosen, scanIntoProjectId || null);
                          setScannedTargets(null);
                          setSelectedScanKeys(new Set());
                        }}
                        className="btn-primary rounded-lg px-3 py-1 text-[11.5px] font-medium disabled:opacity-40"
                      >
                        {t(lang, 'settings.targets.import_selected', { count: selectedScanKeys.size })}
                      </button>
                    </div>
                  </div>
                  <div className="max-h-[240px] overflow-y-auto rounded-xl border border-[var(--border-subtle)] divide-y divide-[var(--border-subtle)]">
                    {scannedTargets.length === 0 ? (
                      <div className="p-5 text-center text-[12px] text-[var(--text-muted)]">
                        {t(lang, 'settings.targets.scan_empty')}
                      </div>
                    ) : (
                      scannedTargets
                        .filter((dt) => {
                          const q = scanQuery.trim().toLowerCase();
                          if (!q) return true;
                          return (
                            dt.project_name.toLowerCase().includes(q) ||
                            dt.workspace_path.toLowerCase().includes(q) ||
                            (dt.ssh_host ?? '').toLowerCase().includes(q)
                          );
                        })
                        .map((dt) => {
                          const key = `${dt.agent_type}::${dt.environment_mode}::${dt.ssh_host ?? ''}::${dt.workspace_path}::${dt.project_name}`;
                          const already = state.targets.some(
                            (tg) =>
                              tg.agent_type === dt.agent_type &&
                              tg.environment_mode === dt.environment_mode &&
                              (tg.ssh_host ?? '') === (dt.ssh_host ?? '') &&
                              tg.workspace_path === dt.workspace_path
                          );
                          const checked = selectedScanKeys.has(key);
                          return (
                            <label
                              key={key}
                              className={`flex items-center justify-between gap-3 px-3 py-2 ${
                                already ? 'opacity-50' : 'cursor-pointer hover:bg-[var(--bg-hover)]'
                              }`}
                            >
                              <div className="flex min-w-0 items-center gap-2.5">
                                <input
                                  type="checkbox"
                                  disabled={already}
                                  checked={already || checked}
                                  onChange={() => {
                                    setSelectedScanKeys((prev) => {
                                      const next = new Set(prev);
                                      if (next.has(key)) next.delete(key);
                                      else next.add(key);
                                      return next;
                                    });
                                  }}
                                  className="h-3.5 w-3.5 shrink-0 accent-zinc-900 dark:accent-zinc-100"
                                />
                                <div className="min-w-0">
                                  <div className="flex items-center gap-1.5">
                                    <span className="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                                      {dt.project_name}
                                    </span>
                                    <AgentBadge agent={dt.agent_type} />
                                    <EnvBadge mode={dt.environment_mode} sshHost={dt.ssh_host} />
                                  </div>
                                  <div className="truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                                    {dt.workspace_path}
                                  </div>
                                </div>
                              </div>
                              {already && (
                                <span className="shrink-0 text-[10.5px] text-[var(--text-muted)]">
                                  {t(lang, 'settings.targets.already_imported')}
                                </span>
                              )}
                            </label>
                          );
                        })
                    )}
                  </div>
                </div>
              )}

              {state.last_import_summary && (
                <div className="rounded-xl border border-emerald-500/25 bg-emerald-500/10 px-4 py-2.5 text-[12.5px] text-emerald-700 dark:text-emerald-300">
                  {state.last_import_summary}
                </div>
              )}

              {state.last_import_warnings.length > 0 && (
                <div className="space-y-1 rounded-xl border border-amber-500/25 bg-amber-500/10 px-4 py-2.5 text-[12px] text-amber-700 dark:text-amber-300">
                  {state.last_import_warnings.map((w, idx) => (
                    <div key={idx} className="flex items-center gap-1.5">
                      <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                      <span>
                        [{w.agent_type}] {w.message}
                      </span>
                    </div>
                  ))}
                </div>
              )}

              {showAddTarget && (
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (!tProjectId || !tLabel.trim()) return;
                    onUpsertTarget({
                      project_id: tProjectId,
                      label: tLabel.trim(),
                      agent_type: tAgent,
                      environment_mode: tMode,
                      ssh_host: tMode === 'client_ssh' ? tSshHost.trim() || null : null,
                      workspace_path: tPath.trim(),
                    });
                    setTLabel('');
                    setTSshHost('');
                    setTPath('');
                    setShowAddTarget(false);
                  }}
                  className="grid grid-cols-2 gap-3 rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-4"
                >
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                      {t(lang, 'detail.project')}
                    </label>
                    <SearchableSelect
                      value={tProjectId}
                      placeholder={t(lang, 'detail.project')}
                      searchPlaceholder={t(lang, 'select.search_project')}
                      emptyText={t(lang, 'select.no_matches')}
                      options={state.projects.map((p) => ({
                        value: p.id,
                        label: p.name,
                        dotColor: resolveProjectColor(p.color_or_icon),
                      }))}
                      onChange={setTProjectId}
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                      {t(lang, 'settings.targets.label')}
                    </label>
                    <input
                      required
                      value={tLabel}
                      onChange={(e) => setTLabel(e.target.value)}
                      className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12.5px] text-[var(--text-primary)]"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                      {t(lang, 'settings.targets.agent')}
                    </label>
                    <select
                      value={tAgent}
                      onChange={(e) => setTAgent(e.target.value as AgentType)}
                      className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[12.5px] text-[var(--text-primary)]"
                    >
                      <option value="antigravity">Antigravity</option>
                      <option value="codex">Codex</option>
                    </select>
                  </div>
                  <div>
                    <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                      {t(lang, 'settings.targets.mode')}
                    </label>
                    <select
                      value={tMode}
                      onChange={(e) => setTMode(e.target.value as EnvironmentMode)}
                      className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[12.5px] text-[var(--text-primary)]"
                    >
                      <option value="local">{t(lang, 'settings.targets.mode.local')}</option>
                      <option value="client_ssh">{t(lang, 'settings.targets.mode.client_ssh')}</option>
                    </select>
                  </div>
                  {tMode === 'client_ssh' && (
                    <div className="col-span-2">
                      <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                        {t(lang, 'settings.targets.ssh_host')}
                      </label>
                      <input
                        value={tSshHost}
                        onChange={(e) => setTSshHost(e.target.value)}
                        placeholder="dev-box-l40s"
                        className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12.5px] text-[var(--text-primary)]"
                      />
                    </div>
                  )}
                  <div className="col-span-2">
                    <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                      {t(lang, 'settings.targets.workspace_path')}
                    </label>
                    <input
                      value={tPath}
                      onChange={(e) => setTPath(e.target.value)}
                      placeholder="/Users/dev/repos/project"
                      className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 font-mono text-[12px] text-[var(--text-primary)]"
                    />
                  </div>
                  <div className="col-span-2 flex justify-end gap-2">
                    <button
                      type="button"
                      onClick={() => setShowAddTarget(false)}
                      className="rounded-lg border border-[var(--border-subtle)] px-3 py-1 text-[12px] text-[var(--text-secondary)]"
                    >
                      {t(lang, 'dispatch.cancel')}
                    </button>
                    <button
                      type="submit"
                      className="rounded-lg btn-primary px-3 py-1 text-[12px] font-medium"
                    >
                      {t(lang, 'project.save')}
                    </button>
                  </div>
                </form>
              )}

              {state.targets.length === 0 ? (
                <div className="rounded-2xl border border-dashed border-[var(--border-strong)] p-8 text-center text-[13px] text-[var(--text-muted)]">
                  {t(lang, 'settings.targets.empty')}
                </div>
              ) : (() => {
                const projNameMap = new Map(state.projects.map((p) => [p.id, p.name]));
                const q = targetQuery.trim().toLowerCase();
                const filteredTargets = state.targets
                  .filter((tg) => {
                    if (targetAgentFilter !== 'all' && tg.agent_type !== targetAgentFilter) return false;
                    const isSsh = tg.environment_mode === 'client_ssh';
                    if (targetEnvFilter === 'ssh' && !isSsh) return false;
                    if (targetEnvFilter === 'local' && isSsh) return false;
                    if (!q) return true;
                    const pName = (projNameMap.get(tg.project_id) ?? '').toLowerCase();
                    return (
                      pName.includes(q) ||
                      tg.label.toLowerCase().includes(q) ||
                      tg.workspace_path.toLowerCase().includes(q) ||
                      (tg.ssh_host ?? '').toLowerCase().includes(q)
                    );
                  })
                  .sort((a, b) => {
                    switch (targetSort) {
                      case 'recent':
                        return b.created_at.localeCompare(a.created_at);
                      case 'agent': {
                        const c = a.agent_type.localeCompare(b.agent_type);
                        return c !== 0 ? c : a.label.localeCompare(b.label);
                      }
                      case 'project':
                      default: {
                        const pa = projNameMap.get(a.project_id) ?? '';
                        const pb = projNameMap.get(b.project_id) ?? '';
                        const c = pa.localeCompare(pb);
                        return c !== 0 ? c : a.label.localeCompare(b.label);
                      }
                    }
                  });

                return (
                  <div className="space-y-3">
                    {/* Targets Filter & Sort Bar */}
                    <div className="flex flex-wrap items-center gap-2">
                      <div className="relative flex min-w-[180px] flex-1 items-center">
                        <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
                        <input
                          type="text"
                          value={targetQuery}
                          onChange={(e) => setTargetQuery(e.target.value)}
                          placeholder={t(lang, 'settings.targets.search')}
                          className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-8 pr-7 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                        />
                        {targetQuery && (
                          <button
                            type="button"
                            onClick={() => setTargetQuery('')}
                            className="absolute right-2 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                          >
                            <X className="h-3.5 w-3.5" />
                          </button>
                        )}
                      </div>

                      <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5 text-[11px] font-medium">
                        {(['all', 'antigravity', 'codex'] as const).map((a) => (
                          <button
                            key={a}
                            type="button"
                            onClick={() => setTargetAgentFilter(a)}
                            className={`rounded-md px-2 py-1 transition ${
                              targetAgentFilter === a
                                ? 'bg-[var(--bg-surface)] font-semibold text-[var(--accent-fg)] shadow-2xs'
                                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                            }`}
                          >
                            {a === 'all' ? t(lang, 'wild.filter.all') : a === 'antigravity' ? 'Antigravity' : 'Codex'}
                          </button>
                        ))}
                      </div>

                      <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5 text-[11px] font-medium">
                        {(['all', 'local', 'ssh'] as const).map((env) => (
                          <button
                            key={env}
                            type="button"
                            onClick={() => setTargetEnvFilter(env)}
                            className={`rounded-md px-2 py-1 transition ${
                              targetEnvFilter === env
                                ? 'bg-[var(--bg-surface)] font-semibold text-[var(--accent-fg)] shadow-2xs'
                                : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                            }`}
                          >
                            {t(lang, `wild.env.${env}`)}
                          </button>
                        ))}
                      </div>

                      <div className="relative shrink-0">
                        <select
                          value={targetSort}
                          onChange={(e) => setTargetSort(e.target.value as 'project' | 'recent' | 'agent')}
                          className="h-8 appearance-none rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-2.5 pr-7 text-[11.5px] font-medium text-[var(--text-secondary)] focus:border-[var(--accent-border)] focus:outline-none"
                        >
                          <option value="project">{t(lang, 'settings.targets.sort.project')}</option>
                          <option value="recent">{t(lang, 'settings.targets.sort.recent')}</option>
                          <option value="agent">{t(lang, 'settings.targets.sort.agent')}</option>
                        </select>
                        <ChevronDown className="pointer-events-none absolute right-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]" />
                      </div>
                    </div>

                    {filteredTargets.length === 0 ? (
                      <div className="rounded-xl border border-dashed border-[var(--border-subtle)] p-6 text-center text-[12px] text-[var(--text-muted)]">
                        {t(lang, 'select.no_matches')}
                      </div>
                    ) : (
                      <div className="space-y-2.5">
                        {filteredTargets.map((target) => {
                          const project = state.projects.find((p) => p.id === target.project_id);
                          const isDefault = project?.default_target_id === target.id;
                          return (
                            <div
                              key={target.id}
                              className="flex items-center justify-between gap-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3.5"
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                                    {target.label}
                                  </span>
                                  <AgentBadge agent={target.agent_type} />
                                  <EnvBadge mode={target.environment_mode} sshHost={target.ssh_host} />
                                  {isDefault && (
                                    <span className="inline-flex items-center gap-1 rounded-full bg-[var(--bg-elevated)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--text-primary)] border border-[var(--border-subtle)]">
                                      <Star className="h-2.5 w-2.5 fill-current" />
                                      {t(lang, 'settings.targets.default')}
                                    </span>
                                  )}
                                </div>
                                <div className="mt-1 flex items-center gap-2 text-[11.5px] text-[var(--text-muted)]">
                                  {project && <span className="font-medium text-[var(--text-secondary)]">{project.name}</span>}
                                  <span className="truncate font-mono">{target.workspace_path}</span>
                                </div>
                              </div>

                              <div className="flex shrink-0 items-center gap-1.5">
                                {project && !isDefault && (
                                  <button
                                    type="button"
                                    onClick={() => onSetDefaultTarget(project.id, target.id)}
                                    className="rounded-lg border border-[var(--border-subtle)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                                  >
                                    {t(lang, 'settings.targets.set_default')}
                                  </button>
                                )}
                                <button
                                  type="button"
                                  onClick={() => onDeleteTarget(target.id)}
                                  className="rounded-lg p-1.5 text-[var(--text-muted)] hover:bg-rose-500/15 hover:text-rose-500"
                                >
                                  <Trash2 className="h-3.5 w-3.5" />
                                </button>
                              </div>
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })()}
            </>
          )}

          {tab === 'reminders' && (
            <>
              {/* Authorization & Sync Header Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5 space-y-4">
                <div className="flex items-start justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <ListChecks className="h-5 w-5" />
                    </div>
                    <div>
                      <h2 className="text-[14.5px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.reminders.title')}
                      </h2>
                      <p className="mt-0.5 text-[12.5px] leading-relaxed text-[var(--text-muted)]">
                        {t(lang, 'settings.reminders.desc')}
                      </p>
                    </div>
                  </div>
                  <span
                    className={`inline-flex shrink-0 items-center gap-1.5 rounded-full px-3 py-1 text-[11.5px] font-semibold ${
                      reminders.auth_status === 'authorized'
                        ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                        : reminders.auth_status === 'denied' || reminders.auth_status === 'restricted'
                        ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                        : 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                    }`}
                  >
                    <span
                      className={`h-1.5 w-1.5 rounded-full ${
                        reminders.auth_status === 'authorized'
                          ? 'bg-emerald-500'
                          : reminders.auth_status === 'denied' || reminders.auth_status === 'restricted'
                          ? 'bg-rose-500'
                          : 'bg-amber-500'
                      }`}
                    />
                    {t(lang, `settings.reminders.status.${reminders.auth_status}`)}
                  </span>
                </div>

                {reminders.auth_status === 'denied' && (
                  <div className="rounded-xl border border-amber-500/25 bg-amber-500/10 px-3.5 py-2.5 text-[12px] text-amber-700 dark:text-amber-300">
                    {t(lang, 'settings.reminders.denied_hint')}
                  </div>
                )}

                {reminders.last_sync_result && (
                  <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12px] text-[var(--text-secondary)] tabular-nums">
                    {t(lang, 'settings.reminders.summary', {
                      time: formatShortTime(reminders.last_sync_result.synced_at),
                      projects: reminders.last_sync_result.synced_projects,
                      pushed: reminders.last_sync_result.pushed_to_reminders,
                      pulled: reminders.last_sync_result.pulled_from_reminders,
                      status:
                        reminders.last_sync_result.status_synced_to_reminders +
                        reminders.last_sync_result.status_synced_from_reminders,
                    })}
                  </div>
                )}

                <div className="flex flex-wrap items-center gap-2.5">
                  {reminders.auth_status !== 'authorized' ? (
                    <motion.button
                      whileTap={{ scale: 0.97 }}
                      type="button"
                      onClick={onRemindersRequestAccess}
                      className="btn-primary inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-[12.5px] font-medium"
                    >
                      <ListChecks className="h-4 w-4" />
                      {t(lang, 'settings.reminders.request_access')}
                    </motion.button>
                  ) : (
                    <motion.button
                      whileTap={{ scale: 0.97 }}
                      type="button"
                      disabled={reminders.is_syncing}
                      onClick={() => onRemindersSyncNow(null)}
                      className="btn-primary inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-[12.5px] font-medium disabled:opacity-50"
                    >
                      <RefreshCw className={`h-3.5 w-3.5 ${reminders.is_syncing ? 'animate-spin' : ''}`} />
                      {reminders.is_syncing
                        ? t(lang, 'settings.reminders.syncing')
                        : t(lang, 'settings.reminders.sync_all')}
                    </motion.button>
                  )}
                  <motion.button
                    whileTap={{ scale: 0.97 }}
                    type="button"
                    onClick={onRemindersRefreshLists}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)]"
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    {t(lang, 'settings.reminders.refresh')}
                  </motion.button>
                </div>
              </div>

              {/* Per-Project Mappings */}
              <div className="space-y-3">
                <div>
                  <h3 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                    {t(lang, 'settings.reminders.mappings_title')}
                  </h3>
                  <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
                    {t(lang, 'settings.reminders.mappings_desc')}
                  </p>
                </div>

                {(() => {
                  const isAuthorized = reminders.auth_status === 'authorized';
                  const recMap = isAuthorized
                    ? computeOneToOneRecommendations(
                        state.projects,
                        reminders.lists,
                        reminders.mappings
                      )
                    : new Map();
                  const ownerByListId = new Map<string, { projectId: string; projectName: string }>();
                  const projectNameById = new Map(state.projects.map((p) => [p.id, p.name]));
                  for (const m of reminders.mappings) {
                    ownerByListId.set(m.reminder_list_id, {
                      projectId: m.project_id,
                      projectName: projectNameById.get(m.project_id) ?? m.project_id,
                    });
                  }
                  const recs = Array.from(recMap.entries());

                  return (
                    <>
                      {recs.length > 0 && (
                        <div className="flex items-center justify-between gap-3 rounded-xl border border-emerald-500/25 bg-emerald-500/[0.06] px-4 py-2.5">
                          <div className="flex min-w-0 items-center gap-2 text-[12px] text-emerald-800 dark:text-emerald-300">
                            <Sparkles className="h-3.5 w-3.5 shrink-0" />
                            <span className="truncate">
                              {t(lang, 'onboarding.reminders.apply_all_bar', { count: recs.length })}
                            </span>
                          </div>
                          <button
                            type="button"
                            onClick={() => {
                              for (const [projectId, best] of recs) {
                                onRemindersSetMapping({
                                  projectId,
                                  reminderListId: best.list.id,
                                  reminderListName: best.list.title,
                                  enabled: true,
                                });
                              }
                            }}
                            className="btn-primary shrink-0 rounded-lg px-3 py-1.5 text-[11.5px] font-medium"
                          >
                            {t(lang, 'onboarding.reminders.apply_all_btn', { count: recs.length })}
                          </button>
                        </div>
                      )}

                      {state.projects.length === 0 ? (
                        <div className="rounded-2xl border border-dashed border-[var(--border-strong)] p-8 text-center text-[12.5px] text-[var(--text-muted)]">
                          {t(lang, 'settings.reminders.no_projects')}
                        </div>
                      ) : (() => {
                        const rq = reminderQuery.trim().toLowerCase();
                        const displayedProjects = state.projects
                          .filter((p) => {
                            const m = mappingByProject.get(p.id);
                            if (reminderBindFilter === 'linked' && !m) return false;
                            if (reminderBindFilter === 'unlinked' && m) return false;
                            if (!rq) return true;
                            return (
                              p.name.toLowerCase().includes(rq) ||
                              (m?.reminder_list_name ?? '').toLowerCase().includes(rq)
                            );
                          })
                          .sort((a, b) => {
                            switch (reminderSort) {
                              case 'linked': {
                                const la = mappingByProject.has(a.id) ? 0 : 1;
                                const lb = mappingByProject.has(b.id) ? 0 : 1;
                                if (la !== lb) return la - lb;
                                return a.name.localeCompare(b.name);
                              }
                              case 'name':
                                return a.name.localeCompare(b.name);
                              case 'recent':
                              default: {
                                const ta = projectLastActivity.get(a.id) ?? '';
                                const tb = projectLastActivity.get(b.id) ?? '';
                                const cmp = tb.localeCompare(ta);
                                return cmp !== 0 ? cmp : a.name.localeCompare(b.name);
                              }
                            }
                          });

                        return (
                          <div className="space-y-2.5">
                            {/* Reminders Project Filter & Sort Toolbar */}
                            <div className="flex flex-wrap items-center gap-2">
                              <div className="relative flex min-w-[180px] flex-1 items-center">
                                <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
                                <input
                                  type="text"
                                  value={reminderQuery}
                                  onChange={(e) => setReminderQuery(e.target.value)}
                                  placeholder={t(lang, 'settings.reminders.search')}
                                  className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-8 pr-7 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                                />
                                {reminderQuery && (
                                  <button
                                    type="button"
                                    onClick={() => setReminderQuery('')}
                                    className="absolute right-2 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                                  >
                                    <X className="h-3.5 w-3.5" />
                                  </button>
                                )}
                              </div>

                              <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5 text-[11px] font-medium">
                                {(['all', 'linked', 'unlinked'] as const).map((bf) => (
                                  <button
                                    key={bf}
                                    type="button"
                                    onClick={() => setReminderBindFilter(bf)}
                                    className={`rounded-md px-2 py-1 transition ${
                                      reminderBindFilter === bf
                                        ? 'bg-[var(--bg-surface)] font-semibold text-[var(--accent-fg)] shadow-2xs'
                                        : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                                    }`}
                                  >
                                    {t(lang, `settings.reminders.filter.${bf}`)}
                                  </button>
                                ))}
                              </div>

                              <div className="relative shrink-0">
                                <select
                                  value={reminderSort}
                                  onChange={(e) =>
                                    setReminderSort(e.target.value as 'recent' | 'name' | 'linked')
                                  }
                                  className="h-8 appearance-none rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-2.5 pr-7 text-[11.5px] font-medium text-[var(--text-secondary)] focus:border-[var(--accent-border)] focus:outline-none"
                                >
                                  <option value="recent">{t(lang, 'settings.reminders.sort.recent')}</option>
                                  <option value="name">{t(lang, 'settings.reminders.sort.name')}</option>
                                  <option value="linked">{t(lang, 'settings.reminders.sort.linked')}</option>
                                </select>
                                <ChevronDown className="pointer-events-none absolute right-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]" />
                              </div>
                            </div>

                            {displayedProjects.length === 0 ? (
                              <div className="rounded-xl border border-dashed border-[var(--border-subtle)] p-6 text-center text-[12px] text-[var(--text-muted)]">
                                {t(lang, 'select.no_matches')}
                              </div>
                            ) : (
                              <div className="overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] divide-y divide-[var(--border-subtle)]">
                                {displayedProjects.map((project) => {
                            const mapping = mappingByProject.get(project.id);
                            const projTaskCount = state.tasks.filter(
                              (tk) => tk.project_id === project.id && tk.status !== 'archived'
                            ).length;
                            const occupiedByOthers = new Set(
                              reminders.mappings
                                .filter((m) => m.project_id !== project.id)
                                .map((m) => m.reminder_list_id)
                            );
                            const sortedLists = sortReminderListsBySimilarity(
                              project.name,
                              reminders.lists,
                              0.35,
                              occupiedByOthers
                            );
                            const bestMatch = !mapping ? recMap.get(project.id) ?? null : null;
                            const exactMatchExists = reminders.lists.some(
                              (l) => l.title.toLowerCase() === project.name.toLowerCase()
                            );

                            return (
                              <div
                                key={project.id}
                                className="grid grid-cols-[minmax(0,1fr)_200px_148px] items-center gap-4 px-4 py-3.5 transition hover:bg-[var(--bg-hover)]/40"
                              >
                                {/* Col 1: Project Identity */}
                                <div className="flex min-w-0 items-center gap-3">
                                  <ProjectBadgeIcon
                                    name={project.name}
                                    colorOrIcon={project.color_or_icon}
                                    size="md"
                                  />
                                  <div className="min-w-0">
                                    <div className="flex items-center gap-1.5">
                                      <span
                                        title={project.name}
                                        className="truncate text-[13.5px] font-semibold text-[var(--text-primary)]"
                                      >
                                        {project.name}
                                      </span>
                                      <span className="shrink-0 font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
                                        {projTaskCount}
                                      </span>
                                    </div>
                                    <div className="mt-0.5 truncate text-[11.5px] text-[var(--text-muted)]">
                                      {mapping
                                        ? mapping.last_synced_at
                                          ? t(lang, 'settings.reminders.last_synced', {
                                              time: formatShortTime(mapping.last_synced_at),
                                            })
                                          : t(lang, 'settings.reminders.never_synced')
                                        : t(lang, 'settings.reminders.not_linked')}
                                    </div>
                                  </div>
                                </div>

                                {/* Col 2: Fixed-width aligned Searchable Reminders List Picker (strict 1:1) */}
                                <SearchableSelect
                                  disabled={!isAuthorized}
                                  value={mapping?.reminder_list_id ?? ''}
                                  placeholder={t(lang, 'settings.reminders.select_list')}
                                  searchPlaceholder={t(lang, 'select.search_list')}
                                  emptyText={t(lang, 'select.no_matches')}
                                  allowClear
                                  clearLabel={t(lang, 'select.clear_unlink')}
                                  options={sortedLists.map(({ list, isRecommended, isOccupied }) => {
                                    const owner = ownerByListId.get(list.id);
                                    return {
                                      value: list.id,
                                      label: list.title,
                                      sublabel:
                                        isOccupied && owner
                                          ? t(lang, 'settings.reminders.bound_to', {
                                              project: owner.projectName,
                                            })
                                          : undefined,
                                      dotColor: list.color,
                                      disabled: isOccupied,
                                      recommended: isRecommended && !isOccupied,
                                      badge:
                                        isRecommended && !isOccupied
                                          ? t(lang, 'onboarding.reminders.recommended_tag')
                                          : undefined,
                                    };
                                  })}
                                  createActionLabel={(q) => t(lang, 'select.create_list', { name: q })}
                                  onCreateFromQuery={(q) => onRemindersCreateListAndMap(project.id, q)}
                                  onChange={(listId) => {
                                    if (!listId) {
                                      onRemindersRemoveMapping(project.id);
                                      return;
                                    }
                                    const list = reminders.lists.find((l) => l.id === listId);
                                    if (list) {
                                      onRemindersSetMapping({
                                        projectId: project.id,
                                        reminderListId: list.id,
                                        reminderListName: list.title,
                                        enabled: true,
                                      });
                                    }
                                  }}
                                />

                                {/* Col 3: Fixed-width aligned Action Slot */}
                                <div className="flex items-center justify-end gap-1.5">
                                  {mapping ? (
                                    <>
                                      <button
                                        type="button"
                                        role="switch"
                                        aria-checked={mapping.enabled}
                                        onClick={() =>
                                          onRemindersSetMapping({
                                            projectId: project.id,
                                            reminderListId: mapping.reminder_list_id,
                                            reminderListName: mapping.reminder_list_name,
                                            enabled: !mapping.enabled,
                                          })
                                        }
                                        className={`relative inline-flex h-5.5 w-9.5 shrink-0 cursor-pointer items-center rounded-full p-0.5 transition-colors ${
                                          mapping.enabled
                                            ? 'bg-[var(--btn-primary-bg)]'
                                            : 'border border-[var(--border-strong)] bg-[var(--bg-elevated)]'
                                        }`}
                                      >
                                        <motion.span
                                          layout
                                          transition={SPRING_PILL}
                                          className={`h-4 w-4 rounded-full shadow-xs ${
                                            mapping.enabled
                                              ? 'ml-auto bg-[var(--btn-primary-fg)]'
                                              : 'bg-[var(--text-muted)]'
                                          }`}
                                        />
                                      </button>

                                      {mapping.enabled && isAuthorized && (
                                        <button
                                          type="button"
                                          disabled={reminders.is_syncing}
                                          onClick={() => onRemindersSyncNow(project.id)}
                                          title={t(lang, 'settings.reminders.sync_project')}
                                          className="inline-flex h-8 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-40"
                                        >
                                          <RefreshCw
                                            className={`h-3 w-3 ${reminders.is_syncing ? 'animate-spin' : ''}`}
                                          />
                                          <span>{t(lang, 'settings.reminders.sync_project')}</span>
                                        </button>
                                      )}

                                      <button
                                        type="button"
                                        onClick={() => onRemindersRemoveMapping(project.id)}
                                        title={t(lang, 'settings.reminders.unlink')}
                                        className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-rose-500/12 hover:text-rose-500"
                                      >
                                        <Unlink className="h-3.5 w-3.5" />
                                      </button>
                                    </>
                                  ) : isAuthorized && bestMatch ? (
                                    <button
                                      type="button"
                                      title={bestMatch.list.title}
                                      onClick={() =>
                                        onRemindersSetMapping({
                                          projectId: project.id,
                                          reminderListId: bestMatch.list.id,
                                          reminderListName: bestMatch.list.title,
                                          enabled: true,
                                        })
                                      }
                                      className="inline-flex h-8 w-full items-center justify-center gap-1 rounded-lg border border-emerald-500/30 bg-emerald-500/[0.08] px-2 text-[11.5px] font-medium text-emerald-700 transition hover:border-emerald-500/55 dark:text-emerald-300"
                                    >
                                      <Sparkles className="h-3 w-3 shrink-0" />
                                      <span className="truncate">
                                        {t(lang, 'onboarding.reminders.apply_recommended', {
                                          name: bestMatch.list.title,
                                        })}
                                      </span>
                                    </button>
                                  ) : isAuthorized && !exactMatchExists ? (
                                    <button
                                      type="button"
                                      title={t(lang, 'settings.reminders.create_matching', { name: project.name })}
                                      onClick={() => onRemindersCreateListAndMap(project.id, project.name)}
                                      className="inline-flex h-8 w-full items-center justify-center gap-1 rounded-lg border border-dashed border-[var(--border-strong)] px-2.5 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--text-primary)] hover:text-[var(--text-primary)]"
                                    >
                                      <Plus className="h-3 w-3 shrink-0" />
                                      <span className="truncate">{t(lang, 'settings.reminders.create_matching_short')}</span>
                                    </button>
                                  ) : (
                                    <span className="text-[11.5px] text-[var(--text-muted)]">—</span>
                                  )}
                                </div>
                              </div>
                            );
                          })}
                              </div>
                            )}
                          </div>
                        );
                      })()}
                    </>
                  );
                })()}
              </div>
            </>
          )}

          {tab === 'rules' && (() => {
            const notifStatus = state.notification_auth_status ?? 'not_determined';
            const notifAuthorized = notifStatus === 'authorized' || notifStatus === 'provisional';
            const TRIGGER_TIMINGS: HandoffTrigger[] = [
              'on_waiting_input',
              'on_session_failed',
              'on_all_sessions_done',
              'on_turn_done',
            ];

            const getGlobalRule = (trigger: HandoffTrigger): HandoffRule | undefined =>
              state.rules.find((r) => r.scope === 'global' && !r.scope_id && r.trigger_event === trigger);

            const updateGlobalTiming = (
              trigger: HandoffTrigger,
              patch: {
                notifyMode?: 'off' | 'persistent' | 'banner';
                sound?: boolean;
                onlyBackground?: boolean;
                dndRespect?: boolean;
              }
            ) => {
              const now = new Date().toISOString();
              const existing = getGlobalRule(trigger);
              const existingNotify = existing?.actions.find(
                (a): a is { type: 'notify'; mode: NotifyMode; sound: boolean } => a.type === 'notify'
              );
              const nonNotifyActions = (existing?.actions ?? []).filter((a) => a.type !== 'notify');

              const curMode: 'off' | 'persistent' | 'banner' =
                !existing || !existing.enabled || !existingNotify || existingNotify.mode === 'silent'
                  ? 'off'
                  : existingNotify.mode === 'banner'
                  ? 'banner'
                  : 'persistent';
              const nextMode = patch.notifyMode ?? curMode;
              const nextSound = patch.sound ?? existingNotify?.sound ?? true;
              const nextOnlyBg =
                patch.onlyBackground ??
                existing?.conditions.only_background ??
                (trigger !== 'on_session_failed');
              const nextDnd = patch.dndRespect ?? existing?.conditions.dnd_respect ?? true;

              const nextActions: HandoffRule['actions'] =
                nextMode === 'off'
                  ? nonNotifyActions
                  : [{ type: 'notify', mode: nextMode, sound: nextSound }, ...nonNotifyActions];

              onUpsertRule({
                id: existing?.id ?? crypto.randomUUID(),
                scope: 'global',
                scope_id: null,
                trigger_event: trigger,
                conditions: {
                  dnd_respect: nextDnd,
                  only_background: nextOnlyBg,
                },
                actions: nextActions,
                enabled: nextActions.length > 0,
                created_at: existing?.created_at ?? now,
                updated_at: now,
              });
            };

            return (
            <div className="space-y-4">
              {/* 1. Native macOS System Notification Status & Test Bar */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="flex items-start gap-3">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <BellRing className="h-4.5 w-4.5" />
                    </div>
                    <div>
                      <div className="flex flex-wrap items-center gap-2">
                        <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                          {t(lang, 'settings.rules.notif_panel.title')}
                        </h2>
                        <span
                          className={`inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-semibold ${
                            notifAuthorized
                              ? 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
                              : notifStatus === 'denied'
                              ? 'bg-rose-500/15 text-rose-700 dark:text-rose-300'
                              : 'bg-amber-500/15 text-amber-700 dark:text-amber-300'
                          }`}
                        >
                          {t(lang, `settings.rules.notif_panel.status.${notifStatus}`)}
                        </span>
                      </div>
                      <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
                        {t(lang, 'settings.rules.notif_panel.desc')}
                      </p>
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    {!notifAuthorized && notifStatus !== 'unsupported' && (
                      <button
                        type="button"
                        onClick={onRequestNotificationPermission}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-[12px] font-medium text-amber-800 transition hover:bg-amber-500/20 dark:text-amber-300"
                      >
                        {notifStatus === 'denied'
                          ? t(lang, 'settings.rules.notif_panel.open_settings_btn')
                          : t(lang, 'settings.rules.notif_panel.request_btn')}
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={isSendingTestNotif}
                      onClick={() => {
                        setIsSendingTestNotif(true);
                        setTestNotifFeedback(null);
                        void onSendTestNotification()
                          .then((res) => {
                            if (res.ok) {
                              setTestNotifFeedback({
                                ok: true,
                                message: t(lang, 'settings.rules.notif_panel.test_ok'),
                              });
                            } else {
                              setTestNotifFeedback({
                                ok: false,
                                message: res.error || t(lang, 'settings.rules.notif_panel.denied_hint'),
                              });
                            }
                          })
                          .finally(() => setIsSendingTestNotif(false));
                      }}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-50"
                    >
                      <BellRing className="h-3.5 w-3.5" />
                      {isSendingTestNotif
                        ? t(lang, 'settings.rules.notif_panel.testing')
                        : t(lang, 'settings.rules.notif_panel.test_btn')}
                    </button>
                  </div>
                </div>

                {notifStatus === 'denied' && (
                  <p className="rounded-lg border border-rose-500/25 bg-rose-500/[0.06] px-3 py-2 text-[12px] text-rose-700 dark:text-rose-300">
                    {t(lang, 'settings.rules.notif_panel.denied_hint')}
                  </p>
                )}

                {testNotifFeedback && (
                  <p
                    className={`rounded-lg border px-3 py-1.5 text-[12px] ${
                      testNotifFeedback.ok
                        ? 'border-emerald-500/25 bg-emerald-500/[0.06] text-emerald-700 dark:text-emerald-300'
                        : 'border-rose-500/25 bg-rose-500/[0.06] text-rose-700 dark:text-rose-300'
                    }`}
                  >
                    {testNotifFeedback.message}
                  </p>
                )}
              </div>

              {/* 1.5 AI Notification Summary (MCP) Toggle */}
              {(() => {
                const aiSummaryEnabled = state.ai_notification_summary ?? true;
                return (
                  <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4">
                    <div className="flex items-start justify-between gap-4">
                      <div className="flex items-start gap-3">
                        <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                          <Sparkles className="h-4 w-4" />
                        </div>
                        <div>
                          <div className="flex flex-wrap items-center gap-2">
                            <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                              {t(lang, 'settings.rules.ai_summary.title')}
                            </h2>
                            <span
                              className={`inline-flex items-center rounded-full px-2 py-0.5 text-[10.5px] font-semibold ${
                                aiSummaryEnabled
                                  ? 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
                                  : 'bg-[var(--bg-elevated)] text-[var(--text-muted)]'
                              }`}
                            >
                              {t(lang, aiSummaryEnabled ? 'settings.rules.ai_summary.on' : 'settings.rules.ai_summary.off')}
                            </span>
                          </div>
                          <p className="mt-0.5 text-[12px] leading-relaxed text-[var(--text-muted)]">
                            {t(lang, 'settings.rules.ai_summary.desc')}
                          </p>
                        </div>
                      </div>
                      <button
                        type="button"
                        role="switch"
                        aria-checked={aiSummaryEnabled}
                        onClick={() => onToggleAiNotificationSummary(!aiSummaryEnabled)}
                        className={`relative mt-1 inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full border transition-colors ${
                          aiSummaryEnabled
                            ? 'border-transparent bg-[var(--accent)]'
                            : 'border-[var(--border-strong)] bg-[var(--bg-elevated)]'
                        }`}
                      >
                        <span
                          className={`inline-block h-4.5 w-4.5 transform rounded-full bg-white shadow-xs transition-transform ${
                            aiSummaryEnabled ? 'translate-x-5.5' : 'translate-x-0.5'
                          }`}
                        />
                      </button>
                    </div>
                  </div>
                );
              })()}

              {/* 2. Global Notification Trigger Timings Matrix */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 space-y-3">
                <div>
                  <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">
                    {t(lang, 'settings.rules.timings.title')}
                  </h2>
                  <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
                    {t(lang, 'settings.rules.timings.desc')}
                  </p>
                </div>

                <div className="divide-y divide-[var(--border-subtle)] rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/60">
                  {TRIGGER_TIMINGS.map((trigger) => {
                    const rule = getGlobalRule(trigger);
                    const notifyAct = rule?.actions.find(
                      (a): a is { type: 'notify'; mode: NotifyMode; sound: boolean } =>
                        a.type === 'notify'
                    );
                    const modeValue: 'off' | 'persistent' | 'banner' =
                      !rule || !rule.enabled || !notifyAct || notifyAct.mode === 'silent'
                        ? 'off'
                        : notifyAct.mode === 'banner'
                        ? 'banner'
                        : 'persistent';
                    const isOn = modeValue !== 'off';
                    const soundOn = notifyAct?.sound ?? true;
                    const onlyBg = rule?.conditions.only_background ?? (trigger !== 'on_session_failed');
                    const dndOn = rule?.conditions.dnd_respect ?? true;

                    return (
                      <div key={trigger} className="flex flex-col gap-2.5 p-3.5">
                        <div className="flex flex-wrap items-center justify-between gap-3">
                          <div className="min-w-0 flex-1">
                            <div className="flex items-center gap-2">
                              <span
                                className={`h-2 w-2 shrink-0 rounded-full ${
                                  isOn ? 'bg-emerald-500' : 'bg-zinc-400/50'
                                }`}
                              />
                              <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                                {triggerLabel(lang, trigger)}
                              </span>
                            </div>
                            <p className="mt-0.5 pl-4 text-[11.5px] text-[var(--text-muted)]">
                              {t(lang, `settings.rules.timings.desc.${trigger}`)}
                            </p>
                          </div>

                          <select
                            value={modeValue}
                            onChange={(e) =>
                              updateGlobalTiming(trigger, {
                                notifyMode: e.target.value as 'off' | 'persistent' | 'banner',
                              })
                            }
                            className={`h-8 rounded-lg border px-2.5 text-[12px] font-medium focus:outline-none ${
                              isOn
                                ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                                : 'border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)]'
                            }`}
                          >
                            <option value="off">{t(lang, 'settings.rules.notify_mode.off')}</option>
                            <option value="persistent">
                              {t(lang, 'settings.rules.notify_mode.persistent')}
                            </option>
                            <option value="banner">
                              {t(lang, 'settings.rules.notify_mode.banner')}
                            </option>
                          </select>
                        </div>

                        {isOn && (
                          <div className="flex flex-wrap items-center gap-x-5 gap-y-1.5 pl-4 text-[11.5px] text-[var(--text-secondary)]">
                            <label className="inline-flex cursor-pointer items-center gap-1.5">
                              <input
                                type="checkbox"
                                checked={soundOn}
                                onChange={(e) =>
                                  updateGlobalTiming(trigger, { sound: e.target.checked })
                                }
                                className="h-3.5 w-3.5 rounded accent-[var(--accent)]"
                              />
                              <span>{t(lang, 'settings.rules.sound')}</span>
                            </label>
                            <label className="inline-flex cursor-pointer items-center gap-1.5">
                              <input
                                type="checkbox"
                                checked={onlyBg}
                                onChange={(e) =>
                                  updateGlobalTiming(trigger, { onlyBackground: e.target.checked })
                                }
                                className="h-3.5 w-3.5 rounded accent-[var(--accent)]"
                              />
                              <span>{t(lang, 'settings.rules.bg_only')}</span>
                            </label>
                            <label className="inline-flex cursor-pointer items-center gap-1.5">
                              <input
                                type="checkbox"
                                checked={dndOn}
                                onChange={(e) =>
                                  updateGlobalTiming(trigger, { dndRespect: e.target.checked })
                                }
                                className="h-3.5 w-3.5 rounded accent-[var(--accent)]"
                              />
                              <span>{t(lang, 'settings.rules.dnd')}</span>
                            </label>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* 3. Advanced Scope Override Rules */}
              <div className="space-y-2.5 pt-1">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <h3 className="text-[12px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                      {t(lang, 'settings.rules.advanced_title')}
                    </h3>
                    <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5 text-[11px] font-medium">
                      {(['all', 'global', 'project', 'task'] as const).map((sc) => (
                        <button
                          key={sc}
                          type="button"
                          onClick={() => setRuleScopeFilter(sc)}
                          className={`rounded-md px-2.5 py-1 transition ${
                            ruleScopeFilter === sc
                              ? 'bg-[var(--bg-surface)] font-semibold text-[var(--accent-fg)] shadow-2xs'
                              : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                          }`}
                        >
                          {sc === 'all' ? t(lang, 'settings.rules.filter.all') : scopeLabel(lang, sc)}
                        </button>
                      ))}
                    </div>
                    <label className="inline-flex cursor-pointer items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)]">
                      <input
                        type="checkbox"
                        checked={ruleEnabledOnly}
                        onChange={(e) => setRuleEnabledOnly(e.target.checked)}
                        className="h-3.5 w-3.5 rounded accent-[var(--accent)]"
                      />
                      <span>{t(lang, 'settings.rules.filter.enabled_only')}</span>
                    </label>
                  </div>

                  <button
                    type="button"
                    onClick={() => setShowAddRule((v) => !v)}
                    className="inline-flex items-center gap-1.5 rounded-xl btn-primary px-3.5 py-1.5 text-[12px] font-medium"
                  >
                    <Plus className="h-3.5 w-3.5" />
                    {t(lang, 'settings.rules.add')}
                  </button>
                </div>

                {showAddRule && (
                  <form
                    onSubmit={(e) => {
                      e.preventDefault();
                      const now = new Date().toISOString();
                      const actions: HandoffRule['actions'] = [
                        { type: 'notify', mode: rNotifyMode, sound: rSound },
                      ];
                      if (rAutoOpen) {
                        actions.push({ type: 'open_extracted_url', trigger_mode: 'auto_open' });
                      }
                      onUpsertRule({
                        id: crypto.randomUUID(),
                        scope: rScope,
                        scope_id: rScope === 'global' ? null : rScopeId || null,
                        trigger_event: rTrigger,
                        conditions: { dnd_respect: rDnd, only_background: rBgOnly },
                        actions,
                        enabled: true,
                        created_at: now,
                        updated_at: now,
                      });
                      setShowAddRule(false);
                    }}
                    className="space-y-3 rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-4"
                  >
                    <div className="grid grid-cols-3 gap-3">
                      <div>
                        <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                          {t(lang, 'settings.rules.scope')}
                        </label>
                        <select
                          value={rScope}
                          onChange={(e) => setRScope(e.target.value as HandoffScope)}
                          className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[12.5px]"
                        >
                          <option value="global">{scopeLabel(lang, 'global')}</option>
                          <option value="project">{scopeLabel(lang, 'project')}</option>
                          <option value="task">{scopeLabel(lang, 'task')}</option>
                        </select>
                      </div>
                      <div>
                        <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                          {t(lang, 'settings.rules.trigger')}
                        </label>
                        <select
                          value={rTrigger}
                          onChange={(e) => setRTrigger(e.target.value as HandoffTrigger)}
                          className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[12.5px]"
                        >
                          <option value="on_waiting_input">{triggerLabel(lang, 'on_waiting_input')}</option>
                          <option value="on_turn_done">{triggerLabel(lang, 'on_turn_done')}</option>
                          <option value="on_all_sessions_done">{triggerLabel(lang, 'on_all_sessions_done')}</option>
                          <option value="on_session_failed">{triggerLabel(lang, 'on_session_failed')}</option>
                        </select>
                      </div>
                      <div>
                        <label className="mb-1 block text-[11px] font-medium text-[var(--text-secondary)]">
                          {t(lang, 'settings.rules.notify_mode')}
                        </label>
                        <select
                          value={rNotifyMode}
                          onChange={(e) => setRNotifyMode(e.target.value as NotifyMode)}
                          className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[12.5px]"
                        >
                          <option value="persistent">{t(lang, 'settings.rules.notify_mode.persistent')}</option>
                          <option value="banner">{t(lang, 'settings.rules.notify_mode.banner')}</option>
                          <option value="silent">{t(lang, 'settings.rules.notify_mode.silent')}</option>
                        </select>
                      </div>
                    </div>
                    {rScope === 'project' && (
                      <SearchableSelect
                        value={rScopeId}
                        placeholder={t(lang, 'detail.project')}
                        searchPlaceholder={t(lang, 'select.search_project')}
                        emptyText={t(lang, 'select.no_matches')}
                        options={state.projects.map((p) => ({
                          value: p.id,
                          label: p.name,
                          dotColor: resolveProjectColor(p.color_or_icon),
                        }))}
                        onChange={setRScopeId}
                      />
                    )}
                    <div className="flex flex-wrap gap-4 text-[12px] text-[var(--text-secondary)]">
                      <label className="inline-flex items-center gap-1.5">
                        <input type="checkbox" checked={rSound} onChange={(e) => setRSound(e.target.checked)} className="accent-zinc-900 dark:accent-zinc-100" />
                        {t(lang, 'settings.rules.sound')}
                      </label>
                      <label className="inline-flex items-center gap-1.5">
                        <input type="checkbox" checked={rAutoOpen} onChange={(e) => setRAutoOpen(e.target.checked)} className="accent-zinc-900 dark:accent-zinc-100" />
                        {t(lang, 'settings.rules.auto_open_url')}
                      </label>
                      <label className="inline-flex items-center gap-1.5">
                        <input type="checkbox" checked={rDnd} onChange={(e) => setRDnd(e.target.checked)} className="accent-zinc-900 dark:accent-zinc-100" />
                        {t(lang, 'settings.rules.dnd')}
                      </label>
                      <label className="inline-flex items-center gap-1.5">
                        <input type="checkbox" checked={rBgOnly} onChange={(e) => setRBgOnly(e.target.checked)} className="accent-zinc-900 dark:accent-zinc-100" />
                        {t(lang, 'settings.rules.bg_only')}
                      </label>
                    </div>
                    <div className="flex justify-end gap-2">
                      <button
                        type="button"
                        onClick={() => setShowAddRule(false)}
                        className="rounded-lg border border-[var(--border-subtle)] px-3 py-1 text-[12px] text-[var(--text-secondary)]"
                      >
                        {t(lang, 'dispatch.cancel')}
                      </button>
                      <button
                        type="submit"
                        className="rounded-lg btn-primary px-3 py-1 text-[12px] font-medium"
                      >
                        {t(lang, 'project.save')}
                      </button>
                    </div>
                  </form>
                )}

                <div className="space-y-2">
                  {state.rules
                    .filter((r) => {
                      if (ruleScopeFilter !== 'all' && r.scope !== ruleScopeFilter) return false;
                      if (ruleEnabledOnly && !r.enabled) return false;
                      return true;
                    })
                    .map((rule) => (
                    <div
                      key={rule.id}
                      className={`flex items-center justify-between gap-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3.5 transition ${
                        rule.enabled ? '' : 'opacity-55'
                      }`}
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="rounded-md bg-[var(--bg-elevated)] px-2 py-0.5 text-[11px] font-medium text-[var(--text-primary)] border border-[var(--border-subtle)]">
                            {scopeLabel(lang, rule.scope)}
                          </span>
                          <span className="text-[13px] font-semibold text-[var(--text-primary)]">
                            {triggerLabel(lang, rule.trigger_event)}
                          </span>
                        </div>
                        <div className="mt-1.5 flex flex-wrap gap-1.5 text-[11px] text-[var(--text-secondary)]">
                          {rule.actions.map((act, idx) => (
                            <span
                              key={idx}
                              className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 py-0.5 font-mono"
                            >
                              {act.type === 'notify'
                                ? `notify(${act.mode}${act.sound ? ', sound' : ''})`
                                : act.type === 'open_extracted_url'
                                ? `url(${act.trigger_mode})`
                                : act.type}
                            </span>
                          ))}
                        </div>
                      </div>

                      <div className="flex items-center gap-2">
                        <input
                          type="checkbox"
                          checked={rule.enabled}
                          onChange={(e) => onUpsertRule({ ...rule, enabled: e.target.checked })}
                          className="h-4 w-4 accent-zinc-900 dark:accent-zinc-100"
                        />
                        <button
                          type="button"
                          onClick={() => onDeleteRule(rule.id)}
                          className="rounded-lg p-1.5 text-[var(--text-muted)] hover:bg-rose-500/15 hover:text-rose-500"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
            );
          })()}

          {tab === 'hooks' && (
            <div className="space-y-4">
              {/* Antigravity Lifecycle Hooks Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5 space-y-4">
                <div className="flex items-start justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <Sparkles className="h-5 w-5" />
                    </div>
                    <div>
                      <h2 className="text-[14.5px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.agy_hooks.title')}
                      </h2>
                      <p className="mt-0.5 text-[12.5px] leading-relaxed text-[var(--text-muted)]">
                        {t(lang, 'settings.agy_hooks.desc')}
                      </p>
                    </div>
                  </div>
                  {state.antigravity_hooks_status && (
                    <span
                      className={`inline-flex shrink-0 items-center gap-1.5 rounded-full px-3 py-1 text-[11.5px] font-semibold ${
                        state.antigravity_hooks_status.installed
                          ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                          : 'bg-amber-500/15 text-amber-600 dark:text-amber-400'
                      }`}
                    >
                      <CheckCircle2 className="h-3.5 w-3.5" />
                      {state.antigravity_hooks_status.installed
                        ? t(lang, 'settings.hooks.installed')
                        : t(lang, 'settings.hooks.not_installed')}
                    </span>
                  )}
                </div>

                {state.antigravity_hooks_status && (
                  <div className="space-y-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-3.5 text-[12px]">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.path')}</span>
                      <span className="truncate font-mono text-[var(--text-primary)]">
                        {state.antigravity_hooks_status.hooks_path}
                      </span>
                    </div>
                    {state.antigravity_hooks_status.configured_events.length > 0 && (
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.configured')}</span>
                        <div className="flex flex-wrap justify-end gap-1">
                          {state.antigravity_hooks_status.configured_events.map((ev) => (
                            <span
                              key={ev}
                              className="rounded bg-emerald-500/15 px-1.5 py-0.5 font-mono text-[10.5px] text-emerald-600 dark:text-emerald-300"
                            >
                              {ev}
                            </span>
                          ))}
                        </div>
                      </div>
                    )}
                    {state.antigravity_hooks_status.missing_events.length > 0 && (
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.missing')}</span>
                        <div className="flex flex-wrap justify-end gap-1">
                          {state.antigravity_hooks_status.missing_events.map((ev) => (
                            <span
                              key={ev}
                              className="rounded bg-amber-500/15 px-1.5 py-0.5 font-mono text-[10.5px] text-amber-600 dark:text-amber-300"
                            >
                              {ev}
                            </span>
                          ))}
                        </div>
                      </div>
                    )}
                    {state.antigravity_hooks_status.mcp_config_path && (
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[var(--text-muted)]">{t(lang, 'settings.agy_hooks.mcp_status')}</span>
                        <div className="flex items-center gap-2 min-w-0">
                          <span className="truncate font-mono text-[11px] text-[var(--text-secondary)]">
                            {state.antigravity_hooks_status.mcp_config_path}
                          </span>
                          <span
                            className={`shrink-0 rounded px-1.5 py-0.5 text-[10.5px] font-medium ${
                              state.antigravity_hooks_status.mcp_installed
                                ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-300'
                                : 'bg-amber-500/15 text-amber-600 dark:text-amber-300'
                            }`}
                          >
                            {state.antigravity_hooks_status.mcp_installed
                              ? t(lang, 'settings.agy_hooks.mcp_installed')
                              : t(lang, 'settings.agy_hooks.mcp_missing')}
                          </span>
                        </div>
                      </div>
                    )}
                    {state.last_antigravity_hooks_install_result?.backup_path && (
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.backup')}</span>
                        <span className="truncate font-mono text-[11px] text-[var(--text-secondary)]">
                          {state.last_antigravity_hooks_install_result.backup_path}
                        </span>
                      </div>
                    )}
                  </div>
                )}

                <div className="flex items-center gap-2.5">
                  <button
                    type="button"
                    onClick={onInstallAntigravityHooks}
                    className="inline-flex items-center gap-1.5 rounded-xl btn-primary px-4 py-2 text-[12.5px] font-medium"
                  >
                    <ShieldCheck className="h-4 w-4" />
                    {t(lang, 'settings.hooks.install_btn')}
                  </button>
                  <button
                    type="button"
                    onClick={onRefreshAntigravityHooks}
                    className="inline-flex items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)]"
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    {t(lang, 'settings.hooks.refresh_btn')}
                  </button>
                </div>
              </div>

              {/* SSH Remote Hosts — Unified Bridge & Self-Healing Tunnel Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5 space-y-4">
                <div className="flex items-start justify-between gap-4">
                  <div className="flex items-start gap-3">
                    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)]">
                      <Server className="h-5 w-5" />
                    </div>
                    <div>
                      <h2 className="text-[14.5px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.remote_hosts.title')}
                      </h2>
                      <p className="mt-0.5 text-[12.5px] leading-relaxed text-[var(--text-muted)]">
                        {t(lang, 'settings.remote_hosts.desc')}
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={Boolean(state.is_inspecting_remote_hosts)}
                    onClick={onInspectRemoteHosts}
                    className="inline-flex shrink-0 items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)] disabled:opacity-60"
                  >
                    {state.is_inspecting_remote_hosts ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <RefreshCw className="h-3.5 w-3.5" />
                    )}
                    {state.is_inspecting_remote_hosts
                      ? t(lang, 'settings.remote_hosts.inspecting')
                      : t(lang, 'settings.remote_hosts.inspect_btn')}
                  </button>
                </div>

                {(state.remote_hosts ?? []).length === 0 ? (
                  <div className="rounded-xl border border-dashed border-[var(--border-subtle)] bg-[var(--bg-elevated)]/60 p-4 text-[12.5px] text-[var(--text-muted)]">
                    {t(lang, 'settings.remote_hosts.empty')}
                  </div>
                ) : (
                  <div className="space-y-3">
                    {(state.remote_hosts ?? []).map((rh) => {
                      const isInstalling = state.installing_remote_host === rh.host;
                      const tunnelPillStyle =
                        rh.tunnel_state === 'connected'
                          ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                          : rh.tunnel_state === 'connecting'
                            ? 'bg-sky-500/15 text-sky-600 dark:text-sky-400'
                            : rh.tunnel_state === 'reconnecting'
                              ? 'bg-amber-500/15 text-amber-600 dark:text-amber-400'
                              : 'bg-zinc-500/15 text-[var(--text-muted)]';
                      const tunnelLabel =
                        rh.tunnel_state === 'connected'
                          ? t(lang, 'settings.remote_hosts.tunnel.connected')
                          : rh.tunnel_state === 'connecting'
                            ? t(lang, 'settings.remote_hosts.tunnel.connecting')
                            : rh.tunnel_state === 'reconnecting'
                              ? t(lang, 'settings.remote_hosts.tunnel.reconnecting', {
                                  count: rh.tunnel_reconnect_attempts,
                                })
                              : t(lang, 'settings.remote_hosts.tunnel.disconnected');

                      const badgeCls = (ok: boolean) =>
                        ok
                          ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-300'
                          : 'bg-amber-500/15 text-amber-600 dark:text-amber-300';

                      return (
                        <div
                          key={rh.host}
                          className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-3.5 space-y-3"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex items-center gap-2 min-w-0">
                              <span className="truncate font-mono text-[13px] font-semibold text-[var(--text-primary)]">
                                {rh.host}
                              </span>
                              {rh.remote_home && (
                                <span className="hidden sm:inline truncate font-mono text-[11px] text-[var(--text-muted)]">
                                  ({rh.remote_home})
                                </span>
                              )}
                            </div>
                            <div className="flex items-center gap-1.5">
                              {!rh.reachable && (
                                <span className="inline-flex items-center gap-1 rounded-full bg-rose-500/15 px-2.5 py-0.5 text-[11px] font-medium text-rose-600 dark:text-rose-400">
                                  <AlertTriangle className="h-3 w-3" />
                                  {t(lang, 'settings.remote_hosts.unreachable')}
                                </span>
                              )}
                              <span
                                className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11px] font-semibold ${tunnelPillStyle}`}
                              >
                                <span
                                  className={`h-1.5 w-1.5 rounded-full ${
                                    rh.tunnel_state === 'connected'
                                      ? 'bg-emerald-500'
                                      : rh.tunnel_state === 'connecting'
                                        ? 'bg-sky-500 animate-pulse'
                                        : rh.tunnel_state === 'reconnecting'
                                          ? 'bg-amber-500 animate-pulse'
                                          : 'bg-zinc-400'
                                  }`}
                                />
                                {tunnelLabel}
                              </span>
                            </div>
                          </div>

                          <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${badgeCls(rh.bridge_up_to_date)}`}>
                              {rh.bridge_up_to_date ? <Check className="h-3 w-3" /> : <AlertTriangle className="h-3 w-3" />}
                              {t(lang, 'settings.remote_hosts.bridge')}
                              {rh.bridge_version ? ` v${rh.bridge_version}` : ''}
                            </span>
                            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${badgeCls(rh.antigravity_hooks_installed)}`}>
                              {rh.antigravity_hooks_installed ? <Check className="h-3 w-3" /> : <AlertTriangle className="h-3 w-3" />}
                              {t(lang, 'settings.remote_hosts.agy_hooks')}
                            </span>
                            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${badgeCls(rh.antigravity_mcp_installed)}`}>
                              {rh.antigravity_mcp_installed ? <Check className="h-3 w-3" /> : <AlertTriangle className="h-3 w-3" />}
                              {t(lang, 'settings.remote_hosts.agy_mcp')}
                            </span>
                            {rh.codex_present && (
                              <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${badgeCls(rh.codex_hooks_installed)}`}>
                                {rh.codex_hooks_installed ? <Check className="h-3 w-3" /> : <AlertTriangle className="h-3 w-3" />}
                                {t(lang, 'settings.remote_hosts.codex_hooks')}
                              </span>
                            )}
                            <span className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${badgeCls(rh.remote_socket_present)}`}>
                              {rh.remote_socket_present ? <Check className="h-3 w-3" /> : <AlertTriangle className="h-3 w-3" />}
                              {t(lang, 'settings.remote_hosts.remote_sock')}
                            </span>
                          </div>

                          {(rh.error_message || rh.tunnel_last_error) && (
                            <div className="rounded-lg bg-amber-500/10 px-2.5 py-1.5 font-mono text-[11px] text-amber-600 dark:text-amber-300 break-all">
                              {rh.error_message || rh.tunnel_last_error}
                            </div>
                          )}

                          <div className="flex flex-wrap items-center gap-2 pt-0.5">
                            <button
                              type="button"
                              disabled={isInstalling}
                              onClick={() => onInstallRemoteHost(rh.host)}
                              className="inline-flex items-center gap-1.5 rounded-lg btn-primary px-3 py-1.5 text-[12px] font-medium disabled:opacity-60"
                            >
                              {isInstalling ? (
                                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                              ) : (
                                <Download className="h-3.5 w-3.5" />
                              )}
                              {isInstalling
                                ? t(lang, 'settings.remote_hosts.installing')
                                : t(lang, 'settings.remote_hosts.install_btn')}
                            </button>
                            <button
                              type="button"
                              onClick={() => onReconnectRemoteTunnel(rh.host)}
                              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)]"
                            >
                              <Plug className="h-3.5 w-3.5" />
                              {t(lang, 'settings.remote_hosts.reconnect_btn')}
                            </button>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>

              {/* Codex Lifecycle Hooks Card */}
              <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5 space-y-4">
              <div className="flex items-start justify-between gap-4">
                <div className="flex items-start gap-3">
                  <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-[var(--bg-elevated)] text-[var(--text-primary)] border border-[var(--border-subtle)]">
                    <ShieldCheck className="h-5 w-5" />
                  </div>
                  <div>
                    <h2 className="text-[14.5px] font-semibold text-[var(--text-primary)]">
                      {t(lang, 'settings.hooks.title')}
                    </h2>
                    <p className="mt-0.5 text-[12.5px] leading-relaxed text-[var(--text-muted)]">
                      {t(lang, 'settings.hooks.desc')}
                    </p>
                  </div>
                </div>
                {state.codex_hooks_status && (
                  <span
                    className={`inline-flex shrink-0 items-center gap-1.5 rounded-full px-3 py-1 text-[11.5px] font-semibold ${
                      state.codex_hooks_status.installed
                        ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                        : 'bg-amber-500/15 text-amber-600 dark:text-amber-400'
                    }`}
                  >
                    <CheckCircle2 className="h-3.5 w-3.5" />
                    {state.codex_hooks_status.installed
                      ? t(lang, 'settings.hooks.installed')
                      : t(lang, 'settings.hooks.not_installed')}
                  </span>
                )}
              </div>

              {state.codex_hooks_status && (
                <div className="space-y-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-3.5 text-[12px]">
                  <div className="flex items-center justify-between">
                    <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.path')}</span>
                    <span className="font-mono text-[var(--text-primary)]">{state.codex_hooks_status.hooks_path}</span>
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.configured')}</span>
                    <div className="flex flex-wrap justify-end gap-1">
                      {state.codex_hooks_status.configured_events.map((ev) => (
                        <span key={ev} className="rounded bg-emerald-500/15 px-1.5 py-0.5 font-mono text-[10.5px] text-emerald-600 dark:text-emerald-300">
                          {ev}
                        </span>
                      ))}
                    </div>
                  </div>
                  {state.codex_hooks_status.missing_events.length > 0 && (
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.missing')}</span>
                      <div className="flex flex-wrap justify-end gap-1">
                        {state.codex_hooks_status.missing_events.map((ev) => (
                          <span key={ev} className="rounded bg-amber-500/15 px-1.5 py-0.5 font-mono text-[10.5px] text-amber-600 dark:text-amber-300">
                            {ev}
                          </span>
                        ))}
                      </div>
                    </div>
                  )}
                  {state.last_hooks_install_result?.backup_path && (
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[var(--text-muted)]">{t(lang, 'settings.hooks.backup')}</span>
                      <span className="truncate font-mono text-[11px] text-[var(--text-secondary)]">
                        {state.last_hooks_install_result.backup_path}
                      </span>
                    </div>
                  )}
                </div>
              )}

              <div className="flex items-center gap-2.5">
                <button
                  type="button"
                  onClick={onInstallHooks}
                  className="inline-flex items-center gap-1.5 rounded-xl btn-primary px-4 py-2 text-[12.5px] font-medium"
                >
                  <ShieldCheck className="h-4 w-4" />
                  {t(lang, 'settings.hooks.install_btn')}
                </button>
                <button
                  type="button"
                  onClick={onRefreshHooks}
                  className="inline-flex items-center gap-1.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)]"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                  {t(lang, 'settings.hooks.refresh_btn')}
                </button>
              </div>
              </div>
            </div>
          )}
          </motion.div>
        </AnimatePresence>
      </div>
    </section>
  );
};
