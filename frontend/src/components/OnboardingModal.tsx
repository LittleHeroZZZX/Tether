import React, { useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import {
  ArrowLeft,
  ArrowRight,
  Check,
  CheckCircle2,
  FolderGit2,
  ListChecks,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  Sparkles,
  Terminal,
  X,
} from 'lucide-react';
import type { AppStatePayload, DiscoveredTarget } from '../types';
import { t } from '../i18n';
import { AgentBadge, EnvBadge, ProjectBadgeIcon, TetherLogo } from './Badges';
import { SearchableSelect } from './SearchableSelect';
import { tetherBridge } from '../bridge';
import { EASE_SWIFT, SPRING_MODAL, SPRING_PILL } from '../motion';
import {
  computeOneToOneRecommendations,
  findBestReminderListMatch,
  sortReminderListsBySimilarity,
} from '../utils/similarity';
import { isMacPlatform } from '../utils/platform';

interface OnboardingModalProps {
  state: AppStatePayload;
  onStateChange: (next: AppStatePayload) => void;
  onComplete: () => void;
}

const STEPS = [
  { id: 0, key: 'onboarding.step.permissions', icon: ShieldCheck },
  { id: 1, key: 'onboarding.step.hooks', icon: Terminal },
  { id: 2, key: 'onboarding.step.import', icon: FolderGit2 },
  { id: 3, key: 'onboarding.step.reminders', icon: ListChecks },
] as const;

function targetUniqueKey(dt: DiscoveredTarget): string {
  return `${dt.agent_type}::${dt.environment_mode}::${dt.ssh_host ?? ''}::${dt.workspace_path}::${dt.project_name}`;
}

export const OnboardingModal: React.FC<OnboardingModalProps> = ({
  state,
  onStateChange,
  onComplete,
}) => {
  const lang = state.language;
  const isMac = isMacPlatform(state.platform);
  const visibleSteps = useMemo(
    () => (isMac ? STEPS : STEPS.filter((s) => s.id === 1 || s.id === 2)),
    [isMac]
  );
  const [step, setStep] = useState<number>(() => (isMacPlatform(state.platform) ? 0 : 1));
  const [direction, setDirection] = useState(1);
  const currentStepIdx = Math.max(
    0,
    visibleSteps.findIndex((s) => s.id === step)
  );

  // Step 3: Selective project scan & selection
  const [scannedTargets, setScannedTargets] = useState<DiscoveredTarget[] | null>(null);
  const [isScanning, setIsScanning] = useState(false);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(new Set());
  const [scanQuery, setScanQuery] = useState('');
  const [scanAgentFilter, setScanAgentFilter] = useState<'all' | 'antigravity' | 'codex'>('all');
  const [scanSshOnly, setScanSshOnly] = useState(false);
  const [importFeedback, setImportFeedback] = useState<string | null>(null);

  const existingTargetKeys = useMemo(() => {
    const s = new Set<string>();
    for (const tg of state.targets) {
      s.add(`${tg.agent_type}::${tg.environment_mode}::${tg.ssh_host ?? ''}::${tg.workspace_path}`);
    }
    return s;
  }, [state.targets]);

  const isTargetAlreadyImported = (dt: DiscoveredTarget) =>
    existingTargetKeys.has(
      `${dt.agent_type}::${dt.environment_mode}::${dt.ssh_host ?? ''}::${dt.workspace_path}`
    );

  const runScan = async () => {
    setIsScanning(true);
    setImportFeedback(null);
    try {
      const res = await tetherBridge.discoverTargetsPreview();
      setScannedTargets(res.targets ?? []);
      setSelectedKeys(new Set());
    } finally {
      setIsScanning(false);
    }
  };

  useEffect(() => {
    if (step === 2 && scannedTargets === null && !isScanning) {
      void runScan();
    }
    if (step === 3) {
      void tetherBridge.remindersRefreshLists().then(onStateChange);
    }
  }, [step, scannedTargets, isScanning]);

  const reminders = state.reminders ?? {
    auth_status: 'not_determined' as const,
    lists: [],
    mappings: [],
    last_sync_result: null,
    is_syncing: false,
  };
  const mappingByProject = new Map(reminders.mappings.map((m) => [m.project_id, m]));
  const isRemAuth = reminders.auth_status === 'authorized';
  const axTrusted = Boolean(state.accessibility_trusted);
  const hooksInstalled = Boolean(state.codex_hooks_status?.installed);
  const agyHooksInstalled = Boolean(state.antigravity_hooks_status?.installed);

  const filteredTargets = useMemo(() => {
    if (!scannedTargets) return [];
    const q = scanQuery.trim().toLowerCase();
    const list = scannedTargets.filter((dt) => {
      if (scanAgentFilter !== 'all' && dt.agent_type !== scanAgentFilter) return false;
      if (scanSshOnly && dt.environment_mode !== 'client_ssh') return false;
      if (!q) return true;
      return (
        dt.project_name.toLowerCase().includes(q) ||
        dt.workspace_path.toLowerCase().includes(q) ||
        (dt.ssh_host ?? '').toLowerCase().includes(q) ||
        dt.agent_type.toLowerCase().includes(q)
      );
    });
    if (reminders.lists.length === 0) return list;
    return [...list].sort((a, b) => {
      const sa = findBestReminderListMatch(a.project_name, reminders.lists)?.score ?? 0;
      const sb = findBestReminderListMatch(b.project_name, reminders.lists)?.score ?? 0;
      return sb - sa;
    });
  }, [scannedTargets, scanQuery, scanAgentFilter, scanSshOnly, reminders.lists]);

  const [isAdvancing, setIsAdvancing] = useState(false);

  const handleImportSelected = async (): Promise<AppStatePayload | null> => {
    if (!scannedTargets || selectedKeys.size === 0) return null;
    const chosen = scannedTargets.filter((dt) => selectedKeys.has(targetUniqueKey(dt)));
    if (chosen.length === 0) return null;
    const nextState = await tetherBridge.importSelectedTargets(chosen, true);
    onStateChange(nextState);
    setSelectedKeys(new Set());
    setImportFeedback(t(lang, 'onboarding.import.imported_toast', { count: chosen.length }));
    return nextState;
  };

  const goTo = async (nextStep: number) => {
    if (isAdvancing) return;
    setIsAdvancing(true);
    try {
      if (step === 2 && nextStep > 2 && selectedKeys.size > 0) {
        await handleImportSelected();
      }
      setDirection(nextStep >= step ? 1 : -1);
      setStep(nextStep);
    } finally {
      setIsAdvancing(false);
    }
  };

  const toggleKey = (key: string) => {
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const recommendedMap = useMemo(() => {
    if (!isRemAuth || reminders.lists.length === 0) {
      return new Map<string, { list: (typeof reminders.lists)[number]; score: number }>();
    }
    return computeOneToOneRecommendations(state.projects, reminders.lists, reminders.mappings);
  }, [isRemAuth, reminders.lists, state.projects, reminders.mappings]);

  const recommendedPairs = useMemo(
    () =>
      Array.from(recommendedMap.entries()).map(([projectId, s]) => ({
        projectId,
        listId: s.list.id,
        listName: s.list.title,
        score: s.score,
      })),
    [recommendedMap]
  );

  const listOwnerById = useMemo(() => {
    const projectNameById = new Map(state.projects.map((p) => [p.id, p.name]));
    const owners = new Map<string, { projectId: string; projectName: string }>();
    for (const m of reminders.mappings) {
      owners.set(m.reminder_list_id, {
        projectId: m.project_id,
        projectName: projectNameById.get(m.project_id) ?? m.project_id,
      });
    }
    return owners;
  }, [state.projects, reminders.mappings]);

  const applyAllRecommendations = async () => {
    let latest: AppStatePayload | null = null;
    for (const pair of recommendedPairs) {
      latest = await tetherBridge.remindersSetMapping({
        projectId: pair.projectId,
        reminderListId: pair.listId,
        reminderListName: pair.listName,
        enabled: true,
      });
    }
    if (latest) onStateChange(latest);
  };

  const finishOnboarding = async () => {
    if (step === 2 && selectedKeys.size > 0) {
      await handleImportSelected();
    }
    if (isMac && isRemAuth && reminders.mappings.some((m) => m.enabled)) {
      const res = await tetherBridge.remindersSyncNow(null);
      if (res.state) onStateChange(res.state);
    }
    const next = await tetherBridge.setOnboardingCompleted(true);
    onStateChange(next);
    onComplete();
  };

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.16, ease: EASE_SWIFT }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-xs p-5"
    >
      <motion.div
        initial={{ opacity: 0, scale: 0.96, y: 10 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.97, y: 8 }}
        transition={SPRING_MODAL}
        className="flex max-h-[86vh] w-full max-w-[700px] flex-col overflow-hidden rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] shadow-2xl"
      >
        {/* Top Header + Stepper */}
        <div className="border-b border-[var(--border-subtle)] bg-[var(--bg-rail)] px-6 pt-5 pb-4">
          <div className="flex items-start justify-between gap-4">
            <div className="flex items-center gap-3">
              <TetherLogo size={26} />
              <div>
                <h2 className="text-[16px] font-semibold tracking-tight text-[var(--text-primary)]">
                  {t(lang, 'onboarding.title')}
                </h2>
                <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
                  {t(lang, 'onboarding.subtitle')}
                </p>
              </div>
            </div>
            <button
              type="button"
              onClick={() => void finishOnboarding()}
              title={t(lang, 'onboarding.skip')}
              className="rounded-lg p-1.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          {/* Step Indicator */}
          <div className={`mt-4 grid gap-2 ${visibleSteps.length === 2 ? 'grid-cols-2' : 'grid-cols-4'}`}>
            {visibleSteps.map((s, idx) => {
              const Icon = s.icon;
              const active = step === s.id;
              const done = currentStepIdx > idx;
              return (
                <button
                  key={s.id}
                  type="button"
                  onClick={() => void goTo(s.id)}
                  className={`relative flex items-center gap-2 rounded-xl border px-3 py-2 text-left transition ${
                    active
                      ? 'border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--text-primary)] shadow-2xs'
                      : done
                      ? 'border-[var(--border-subtle)] bg-[var(--bg-surface)]/55 text-[var(--text-secondary)] hover:border-[var(--border-strong)]'
                      : 'border-transparent bg-transparent text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-secondary)]'
                  }`}
                >
                  <span
                    className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[10.5px] font-semibold ${
                      done
                        ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                        : active
                        ? 'bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)]'
                        : 'bg-[var(--bg-elevated)] text-[var(--text-muted)]'
                    }`}
                  >
                    {done ? <Check className="h-3 w-3" /> : idx + 1}
                  </span>
                  <span className="truncate text-[12px] font-medium flex items-center gap-1">
                    <Icon className="h-3.5 w-3.5 shrink-0 opacity-70" />
                    <span className="truncate">{t(lang, s.key)}</span>
                  </span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Animated Step Body */}
        <div className="min-h-[340px] flex-1 overflow-y-auto px-6 py-5">
          <AnimatePresence mode="wait" custom={direction}>
            <motion.div
              key={step}
              initial={{ opacity: 0, x: direction * 16 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: direction * -16 }}
              transition={{ duration: 0.16, ease: EASE_SWIFT }}
              className="space-y-4"
            >
              {/* STEP 1: PERMISSIONS */}
              {step === 0 && (
                <>
                  {/* Accessibility */}
                  <div className="flex items-center justify-between gap-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-4">
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <h3 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                          {t(lang, 'onboarding.ax.title')}
                        </h3>
                        <span
                          className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                            axTrusted
                              ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                              : 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                          }`}
                        >
                          <span
                            className={`h-1.5 w-1.5 rounded-full ${
                              axTrusted ? 'bg-emerald-500' : 'bg-amber-500'
                            }`}
                          />
                          {axTrusted ? t(lang, 'onboarding.ax.granted') : t(lang, 'onboarding.ax.needed')}
                        </span>
                      </div>
                      <p className="mt-1 text-[12px] leading-relaxed text-[var(--text-muted)]">
                        {t(lang, 'onboarding.ax.desc')}
                      </p>
                    </div>
                    {!axTrusted && (
                      <motion.button
                        whileTap={{ scale: 0.96 }}
                        type="button"
                        onClick={() =>
                          void tetherBridge.requestAccessibilityPermission().then(onStateChange)
                        }
                        className="btn-primary shrink-0 rounded-xl px-3.5 py-2 text-[12px] font-medium"
                      >
                        {t(lang, 'onboarding.ax.grant_btn')}
                      </motion.button>
                    )}
                  </div>

                  {/* Apple Reminders Permission */}
                  <div className="flex items-center justify-between gap-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-4">
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <h3 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                          {t(lang, 'onboarding.rem_perm.title')}
                        </h3>
                        <span
                          className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                            isRemAuth
                              ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                              : reminders.auth_status === 'denied'
                              ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                              : 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                          }`}
                        >
                          <span
                            className={`h-1.5 w-1.5 rounded-full ${
                              isRemAuth
                                ? 'bg-emerald-500'
                                : reminders.auth_status === 'denied'
                                ? 'bg-rose-500'
                                : 'bg-amber-500'
                            }`}
                          />
                          {t(lang, `settings.reminders.status.${reminders.auth_status}`)}
                        </span>
                      </div>
                      <p className="mt-1 text-[12px] leading-relaxed text-[var(--text-muted)]">
                        {t(lang, 'onboarding.rem_perm.desc')}
                      </p>
                    </div>
                    {!isRemAuth && (
                      <motion.button
                        whileTap={{ scale: 0.96 }}
                        type="button"
                        onClick={() => void tetherBridge.remindersRequestAccess().then(onStateChange)}
                        className="shrink-0 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3.5 py-2 text-[12px] font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-hover)]"
                      >
                        {t(lang, 'settings.reminders.request_access')}
                      </motion.button>
                    )}
                  </div>

                  <div className="flex justify-end">
                    <button
                      type="button"
                      onClick={() => void tetherBridge.checkPermissions().then(onStateChange)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                    >
                      <RefreshCw className="h-3.5 w-3.5" />
                      {t(lang, 'onboarding.recheck')}
                    </button>
                  </div>
                </>
              )}

              {/* STEP 2: AGENT HOOKS (ANTIGRAVITY + CODEX) */}
              {step === 1 && (
                <div className="space-y-3.5">
                  {/* Antigravity Hooks */}
                  <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-4 space-y-3">
                    <div className="flex items-start justify-between gap-4">
                      <div>
                        <h3 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                          {t(lang, 'settings.agy_hooks.title')}
                        </h3>
                        <p className="mt-0.5 text-[12px] leading-relaxed text-[var(--text-muted)]">
                          {t(lang, 'settings.agy_hooks.desc')}
                        </p>
                      </div>
                      <span
                        className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-semibold ${
                          agyHooksInstalled
                            ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                            : 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                        }`}
                      >
                        <CheckCircle2 className="h-3 w-3" />
                        {agyHooksInstalled
                          ? t(lang, 'settings.hooks.installed')
                          : t(lang, 'settings.hooks.not_installed')}
                      </span>
                    </div>
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate font-mono text-[11px] text-[var(--text-muted)]">
                        {state.antigravity_hooks_status?.hooks_path ?? '~/.gemini/config/hooks.json'}
                      </span>
                      <motion.button
                        whileTap={{ scale: 0.97 }}
                        type="button"
                        onClick={() =>
                          void tetherBridge.installAntigravityHooks().then(onStateChange)
                        }
                        className="btn-primary inline-flex shrink-0 items-center gap-1.5 rounded-xl px-3.5 py-1.5 text-[12px] font-medium"
                      >
                        <ShieldCheck className="h-3.5 w-3.5" />
                        {t(lang, 'settings.hooks.install_btn')}
                      </motion.button>
                    </div>
                  </div>

                  {/* Codex Hooks */}
                  <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-4 space-y-3">
                    <div className="flex items-start justify-between gap-4">
                      <div>
                        <h3 className="text-[13.5px] font-semibold text-[var(--text-primary)]">
                          {t(lang, 'settings.hooks.title')}
                        </h3>
                        <p className="mt-0.5 text-[12px] leading-relaxed text-[var(--text-muted)]">
                          {t(lang, 'onboarding.hooks.subtitle')}
                        </p>
                      </div>
                      <span
                        className={`inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] font-semibold ${
                          hooksInstalled
                            ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                            : 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                        }`}
                      >
                        <CheckCircle2 className="h-3 w-3" />
                        {hooksInstalled
                          ? t(lang, 'settings.hooks.installed')
                          : t(lang, 'settings.hooks.not_installed')}
                      </span>
                    </div>
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate font-mono text-[11px] text-[var(--text-muted)]">
                        {state.codex_hooks_status?.hooks_path ?? '~/.codex/hooks.json'}
                      </span>
                      <motion.button
                        whileTap={{ scale: 0.97 }}
                        type="button"
                        onClick={() => void tetherBridge.installCodexHooks().then(onStateChange)}
                        className="btn-primary inline-flex shrink-0 items-center gap-1.5 rounded-xl px-3.5 py-1.5 text-[12px] font-medium"
                      >
                        <ShieldCheck className="h-3.5 w-3.5" />
                        {t(lang, 'settings.hooks.install_btn')}
                      </motion.button>
                    </div>
                  </div>
                </div>
              )}

              {/* STEP 3: SELECTIVE PROJECT IMPORT */}
              {step === 2 && (
                <div className="space-y-3">
                  <div className="flex items-start justify-between gap-3">
                    <div>
                      <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'onboarding.import.title')}
                      </h3>
                      <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
                        {t(lang, 'onboarding.import.desc')}
                      </p>
                    </div>
                    <button
                      type="button"
                      disabled={isScanning}
                      onClick={() => void runScan()}
                      className="inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-1.5 text-[12px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)] disabled:opacity-50"
                    >
                      <RefreshCw className={`h-3.5 w-3.5 ${isScanning ? 'animate-spin' : ''}`} />
                      {isScanning ? t(lang, 'onboarding.import.scanning') : t(lang, 'onboarding.import.scan_btn')}
                    </button>
                  </div>

                  {importFeedback && (
                    <div className="rounded-xl border border-emerald-500/25 bg-emerald-500/10 px-3.5 py-2 text-[12px] text-emerald-700 dark:text-emerald-300">
                      {importFeedback}
                    </div>
                  )}

                  {scannedTargets && scannedTargets.length > 0 && (
                    <div className="space-y-2">
                      <div className="flex items-center gap-2">
                        <div className="relative flex-1">
                          <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]" />
                          <input
                            type="text"
                            value={scanQuery}
                            onChange={(e) => setScanQuery(e.target.value)}
                            placeholder={t(lang, 'onboarding.import.search')}
                            className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] pl-8 pr-3 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
                          />
                        </div>
                        <button
                          type="button"
                          onClick={() => {
                            const allSelectable = filteredTargets
                              .filter((dt) => !isTargetAlreadyImported(dt))
                              .map(targetUniqueKey);
                            setSelectedKeys(new Set(allSelectable));
                          }}
                          className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                        >
                          {t(lang, 'settings.targets.select_all')}
                        </button>
                        <button
                          type="button"
                          onClick={() => setSelectedKeys(new Set())}
                          className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                        >
                          {t(lang, 'settings.targets.clear_all')}
                        </button>
                      </div>

                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex items-center gap-1">
                          {(['all', 'antigravity', 'codex'] as const).map((ag) => (
                            <button
                              key={ag}
                              type="button"
                              onClick={() => setScanAgentFilter(ag)}
                              className={`rounded-md border px-2 py-0.5 text-[11px] font-medium transition ${
                                scanAgentFilter === ag
                                  ? 'border-[var(--border-strong)] bg-[var(--bg-active)] text-[var(--text-primary)]'
                                  : 'border-[var(--border-subtle)] bg-transparent text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                              }`}
                            >
                              {ag === 'all'
                                ? t(lang, 'wild.filter.all')
                                : ag === 'antigravity'
                                ? 'Antigravity'
                                : 'Codex'}
                            </button>
                          ))}
                          <button
                            type="button"
                            onClick={() => setScanSshOnly((v) => !v)}
                            className={`rounded-md border px-2 py-0.5 font-mono text-[11px] font-medium transition ${
                              scanSshOnly
                                ? 'border-[var(--border-strong)] bg-[var(--bg-active)] text-[var(--text-primary)]'
                                : 'border-[var(--border-subtle)] bg-transparent text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                            }`}
                          >
                            SSH
                          </button>
                        </div>
                        <span className="font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
                          {filteredTargets.length} / {scannedTargets.length}
                        </span>
                      </div>
                    </div>
                  )}

                  <div className="max-h-[285px] overflow-y-auto rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] divide-y divide-[var(--border-subtle)]">
                    {isScanning ? (
                      <div className="p-8 text-center text-[12.5px] text-[var(--text-muted)]">
                        {t(lang, 'onboarding.import.scanning')}
                      </div>
                    ) : !scannedTargets || filteredTargets.length === 0 ? (
                      <div className="p-8 text-center text-[12.5px] text-[var(--text-muted)]">
                        {t(lang, 'settings.targets.scan_empty')}
                      </div>
                    ) : (
                      filteredTargets.map((dt) => {
                        const key = targetUniqueKey(dt);
                        const already = isTargetAlreadyImported(dt);
                        const checked = selectedKeys.has(key);
                        const remHint =
                          reminders.lists.length > 0
                            ? findBestReminderListMatch(dt.project_name, reminders.lists)
                            : null;
                        return (
                          <label
                            key={key}
                            className={`flex items-center justify-between gap-3 px-3.5 py-2.5 text-left transition ${
                              already ? 'opacity-55' : 'cursor-pointer hover:bg-[var(--bg-hover)]'
                            }`}
                          >
                            <div className="flex min-w-0 items-center gap-3">
                              <input
                                type="checkbox"
                                disabled={already}
                                checked={already || checked}
                                onChange={() => toggleKey(key)}
                                className="h-4 w-4 shrink-0 accent-zinc-900 dark:accent-zinc-100"
                              />
                              <div className="min-w-0">
                                <div className="flex flex-wrap items-center gap-1.5">
                                  <span className="truncate text-[13px] font-medium text-[var(--text-primary)]">
                                    {dt.project_name}
                                  </span>
                                  <AgentBadge agent={dt.agent_type} />
                                  <EnvBadge mode={dt.environment_mode} sshHost={dt.ssh_host} />
                                  {remHint && (
                                    <span className="inline-flex items-center gap-1 rounded-md border border-emerald-500/20 bg-emerald-500/[0.06] px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:text-emerald-400">
                                      <Sparkles className="h-2.5 w-2.5" />
                                      {t(lang, 'onboarding.import.matches_reminder', {
                                        name: remHint.list.title,
                                      })}
                                    </span>
                                  )}
                                </div>
                                <div className="mt-0.5 truncate font-mono text-[11px] text-[var(--text-muted)]">
                                  {dt.workspace_path || dt.label}
                                </div>
                              </div>
                            </div>
                            {already && (
                              <span className="shrink-0 rounded-md bg-[var(--bg-elevated)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--text-muted)]">
                                {t(lang, 'settings.targets.already_imported')}
                              </span>
                            )}
                          </label>
                        );
                      })
                    )}
                  </div>

                  {selectedKeys.size > 0 && (
                    <div className="flex justify-end">
                      <motion.button
                        whileTap={{ scale: 0.97 }}
                        type="button"
                        disabled={state.is_importing_targets}
                        onClick={() => void handleImportSelected()}
                        className="btn-primary inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-[12.5px] font-medium"
                      >
                        <Plus className="h-3.5 w-3.5" />
                        {t(lang, 'settings.targets.import_selected', { count: selectedKeys.size })}
                      </motion.button>
                    </div>
                  )}
                </div>
              )}

              {/* STEP 4: APPLE REMINDERS ALIGNMENT */}
              {step === 3 && (
                <div className="space-y-3.5">
                  <div className="flex items-center justify-between gap-3">
                    <div>
                      <h3 className="text-[14px] font-semibold text-[var(--text-primary)]">
                        {t(lang, 'settings.reminders.title')}
                      </h3>
                      <p className="mt-0.5 text-[12px] text-[var(--text-muted)]">
                        {t(lang, 'onboarding.reminders.subtitle')}
                      </p>
                    </div>
                    {!isRemAuth && (
                      <motion.button
                        whileTap={{ scale: 0.96 }}
                        type="button"
                        onClick={() => void tetherBridge.remindersRequestAccess().then(onStateChange)}
                        className="btn-primary shrink-0 rounded-xl px-3.5 py-2 text-[12px] font-medium"
                      >
                        {t(lang, 'settings.reminders.request_access')}
                      </motion.button>
                    )}
                  </div>

                  {recommendedPairs.length > 0 && (
                    <div className="flex items-center justify-between gap-3 rounded-xl border border-emerald-500/25 bg-emerald-500/[0.06] px-3.5 py-2.5">
                      <div className="flex min-w-0 items-center gap-2 text-[12px] text-emerald-800 dark:text-emerald-300">
                        <Sparkles className="h-3.5 w-3.5 shrink-0" />
                        <span className="truncate">
                          {t(lang, 'onboarding.reminders.apply_all_bar', {
                            count: recommendedPairs.length,
                          })}
                        </span>
                      </div>
                      <motion.button
                        whileTap={{ scale: 0.96 }}
                        type="button"
                        onClick={() => void applyAllRecommendations()}
                        className="btn-primary shrink-0 rounded-lg px-3 py-1.5 text-[11.5px] font-medium"
                      >
                        {t(lang, 'onboarding.reminders.apply_all_btn', {
                          count: recommendedPairs.length,
                        })}
                      </motion.button>
                    </div>
                  )}

                  {state.projects.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-[var(--border-strong)] p-7 text-center text-[12.5px] text-[var(--text-muted)]">
                      {t(lang, 'settings.reminders.no_projects')}
                    </div>
                  ) : (
                    <div className="max-h-[250px] overflow-y-auto rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] divide-y divide-[var(--border-subtle)]">
                      {state.projects.map((project) => {
                        const mapping = mappingByProject.get(project.id);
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
                        const bestMatch = !mapping ? recommendedMap.get(project.id) ?? null : null;
                        const exactMatchExists = reminders.lists.some(
                          (l) => l.title.toLowerCase() === project.name.toLowerCase()
                        );
                        return (
                          <div
                            key={project.id}
                            className="grid grid-cols-[minmax(0,1fr)_188px_132px] items-center gap-3 px-3.5 py-2.5"
                          >
                            <div className="flex min-w-0 items-center gap-2.5">
                              <ProjectBadgeIcon
                                name={project.name}
                                colorOrIcon={project.color_or_icon}
                                size="sm"
                              />
                              <span
                                title={project.name}
                                className="truncate text-[13px] font-medium text-[var(--text-primary)]"
                              >
                                {project.name}
                              </span>
                            </div>

                            <SearchableSelect
                              disabled={!isRemAuth}
                              value={mapping?.reminder_list_id ?? ''}
                              placeholder={t(lang, 'settings.reminders.select_list')}
                              searchPlaceholder={t(lang, 'select.search_list')}
                              emptyText={t(lang, 'select.no_matches')}
                              allowClear
                              clearLabel={t(lang, 'select.clear_unlink')}
                              options={sortedLists.map(({ list, isRecommended, isOccupied }) => {
                                const owner = listOwnerById.get(list.id);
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
                              onCreateFromQuery={(q) =>
                                void tetherBridge
                                  .remindersCreateListAndMap(project.id, q)
                                  .then(onStateChange)
                              }
                              onChange={(listId) => {
                                if (!listId) {
                                  void tetherBridge.remindersRemoveMapping(project.id).then(onStateChange);
                                  return;
                                }
                                const list = reminders.lists.find((l) => l.id === listId);
                                if (list) {
                                  void tetherBridge
                                    .remindersSetMapping({
                                      projectId: project.id,
                                      reminderListId: list.id,
                                      reminderListName: list.title,
                                      enabled: true,
                                    })
                                    .then(onStateChange);
                                }
                              }}
                            />

                            <div className="flex items-center justify-end">
                              {mapping ? (
                                <button
                                  type="button"
                                  role="switch"
                                  aria-checked={mapping.enabled}
                                  onClick={() =>
                                    void tetherBridge
                                      .remindersSetMapping({
                                        projectId: project.id,
                                        reminderListId: mapping.reminder_list_id,
                                        reminderListName: mapping.reminder_list_name,
                                        enabled: !mapping.enabled,
                                      })
                                      .then(onStateChange)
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
                              ) : isRemAuth && bestMatch ? (
                                <button
                                  type="button"
                                  title={bestMatch.list.title}
                                  onClick={() =>
                                    void tetherBridge
                                      .remindersSetMapping({
                                        projectId: project.id,
                                        reminderListId: bestMatch.list.id,
                                        reminderListName: bestMatch.list.title,
                                        enabled: true,
                                      })
                                      .then(onStateChange)
                                  }
                                  className="inline-flex h-8 w-full items-center justify-center gap-1 rounded-lg border border-emerald-500/30 bg-emerald-500/[0.08] px-2 text-[11px] font-medium text-emerald-700 transition hover:border-emerald-500/55 dark:text-emerald-300"
                                >
                                  <Sparkles className="h-3 w-3 shrink-0" />
                                  <span className="truncate">
                                    {t(lang, 'onboarding.reminders.apply_recommended', {
                                      name: bestMatch.list.title,
                                    })}
                                  </span>
                                </button>
                              ) : isRemAuth && !exactMatchExists ? (
                                <button
                                  type="button"
                                  title={t(lang, 'settings.reminders.create_matching', { name: project.name })}
                                  onClick={() =>
                                    void tetherBridge
                                      .remindersCreateListAndMap(project.id, project.name)
                                      .then(onStateChange)
                                  }
                                  className="inline-flex h-8 w-full items-center justify-center gap-1 rounded-lg border border-dashed border-[var(--border-strong)] px-2 text-[11px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--text-primary)] hover:text-[var(--text-primary)]"
                                >
                                  <Plus className="h-3 w-3 shrink-0" />
                                  <span className="truncate">
                                    {t(lang, 'settings.reminders.create_matching_short')}
                                  </span>
                                </button>
                              ) : (
                                <span className="text-[11px] text-[var(--text-muted)]">—</span>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              )}
            </motion.div>
          </AnimatePresence>
        </div>

        {/* Footer Actions */}
        <div className="flex items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-rail)] px-6 py-3.5">
          <button
            type="button"
            onClick={() => void finishOnboarding()}
            className="text-[12px] font-medium text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
          >
            {t(lang, 'onboarding.skip')}
          </button>

          <div className="flex items-center gap-2">
            {currentStepIdx > 0 && (
              <button
                type="button"
                disabled={isAdvancing}
                onClick={() => void goTo(visibleSteps[currentStepIdx - 1].id)}
                className="inline-flex items-center gap-1 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-50"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                {t(lang, 'onboarding.back')}
              </button>
            )}
            {currentStepIdx < visibleSteps.length - 1 ? (
              <motion.button
                whileTap={{ scale: 0.97 }}
                type="button"
                disabled={isAdvancing || state.is_importing_targets}
                onClick={() => void goTo(visibleSteps[currentStepIdx + 1].id)}
                className="btn-primary inline-flex items-center gap-1 rounded-xl px-4 py-2 text-[12.5px] font-medium disabled:opacity-50"
              >
                {step === 2 && selectedKeys.size > 0
                  ? t(lang, 'onboarding.import.and_next', { count: selectedKeys.size })
                  : t(lang, 'onboarding.next')}
                <ArrowRight className="h-3.5 w-3.5" />
              </motion.button>
            ) : (
              <motion.button
                whileTap={{ scale: 0.97 }}
                type="button"
                onClick={() => void finishOnboarding()}
                className="btn-primary inline-flex items-center gap-1.5 rounded-xl px-4 py-2 text-[12.5px] font-medium"
              >
                <Check className="h-3.5 w-3.5" />
                {t(lang, 'onboarding.finish')}
              </motion.button>
            )}
          </div>
        </div>
      </motion.div>
    </motion.div>
  );
};
