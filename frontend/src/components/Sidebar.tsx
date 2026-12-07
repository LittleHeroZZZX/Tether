import React, { useEffect, useMemo, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import {
  ArrowUpDown,
  Check,
  FolderPlus,
  Inbox,
  Layers,
  Monitor,
  Moon,
  Pencil,
  Pin,
  Plus,
  Radar,
  Search,
  Settings,
  Sun,
  Trash2,
  X,
} from 'lucide-react';
import type {
  AppAppearance,
  AppLanguage,
  AppStatePayload,
  NavSection,
  Project,
  ProjectScope,
  ProjectSortOption,
  TaskStatus,
} from '../types';
import { sessionBoundTaskIds } from '../types';
import { statusLabel, t } from '../i18n';
import { resolveProjectColor, TetherLogo } from './Badges';
import { tetherBridge } from '../bridge';
import { isImeComposingEvent } from '../utils/ime';
import { isMacPlatform } from '../utils/platform';
import { defaultShortcutConfig, formatShortcutDisplay } from '../utils/shortcuts';
import { SPRING_PILL } from '../motion';

export const ALL_SIDEBAR_STATUS_ORDER: TaskStatus[] = [
  'backlog',
  'attention',
  'in_progress',
  'blocked',
  'in_review',
  'done',
  'archived',
];

export const DEFAULT_SIDEBAR_STATUSES: TaskStatus[] = [
  'backlog',
  'attention',
  'in_progress',
  'blocked',
  'in_review',
];

export const SIDEBAR_STATUS_CHIP_STYLE: Record<TaskStatus, string> = {
  backlog: 'bg-slate-500/14 text-slate-600 dark:text-slate-300',
  attention: 'bg-amber-500/16 text-amber-700 dark:text-amber-300',
  in_progress: 'bg-blue-500/16 text-blue-700 dark:text-blue-300',
  blocked: 'bg-violet-500/16 text-violet-700 dark:text-violet-300',
  in_review: 'bg-emerald-500/16 text-emerald-700 dark:text-emerald-300',
  done: 'bg-teal-500/14 text-teal-700 dark:text-teal-300',
  archived: 'bg-zinc-500/12 text-zinc-500 dark:text-zinc-400',
};

const PROJECT_SORT_OPTIONS: ProjectSortOption[] = [
  'recent',
  'activeCount',
  'attentionFirst',
  'name',
];

interface SidebarProps {
  state: AppStatePayload;
  navSection: NavSection;
  projectScope: ProjectScope;
  selectedStatuses: TaskStatus[];
  projectSort: ProjectSortOption;
  visibleStatuses: TaskStatus[];
  showZeroCounts: boolean;
  onSelectScope: (scope: ProjectScope) => void;
  onToggleGlobalStatus: (status: TaskStatus) => void;
  onChangeProjectSort: (sort: ProjectSortOption) => void;
  onSelectSection: (section: NavSection) => void;
  onOpenNewProject: () => void;
  onEditProject: (project: Project) => void;
  onDeleteProject: (project: Project) => void;
  onTogglePin: (project: Project) => void;
  onOpenQuickAdd: () => void;
  onChangeLanguage: (lang: AppLanguage) => void;
  onChangeAppearance: (app: AppAppearance) => void;
}

export const Sidebar: React.FC<SidebarProps> = ({
  state,
  navSection,
  projectScope,
  selectedStatuses,
  projectSort,
  visibleStatuses,
  showZeroCounts,
  onSelectScope,
  onToggleGlobalStatus,
  onChangeProjectSort,
  onSelectSection,
  onOpenNewProject,
  onEditProject,
  onDeleteProject,
  onTogglePin,
  onOpenQuickAdd,
  onChangeLanguage,
  onChangeAppearance,
}) => {
  const lang = state.language;
  const [projectQuery, setProjectQuery] = useState('');
  const [showProjectSearch, setShowProjectSearch] = useState(false);
  const [sortMenuOpen, setSortMenuOpen] = useState(false);
  const sortMenuRef = useRef<HTMLDivElement | null>(null);
  const projectSearchRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!sortMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (sortMenuRef.current && !sortMenuRef.current.contains(e.target as Node)) {
        setSortMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setSortMenuOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [sortMenuOpen]);

  useEffect(() => {
    if (showProjectSearch) {
      projectSearchRef.current?.focus();
    }
  }, [showProjectSearch]);

  const nonArchivedTasks = useMemo(
    () => state.tasks.filter((tk) => tk.status !== 'archived'),
    [state.tasks]
  );

  // Per-project metrics (status counts, active count, attention score, latest activity timestamp)
  const projectMetrics = useMemo(() => {
    const taskProjectMap = new Map<string, string>();
    const map = new Map<
      string,
      {
        statusCounts: Record<TaskStatus, number>;
        activeCount: number;
        attentionScore: number;
        lastActivityAt: string;
      }
    >();

    for (const p of state.projects) {
      map.set(p.id, {
        statusCounts: {
          backlog: 0,
          attention: 0,
          in_progress: 0,
          blocked: 0,
          in_review: 0,
          done: 0,
          archived: 0,
        },
        activeCount: 0,
        attentionScore: 0,
        lastActivityAt: p.updated_at || p.created_at || '',
      });
    }

    for (const tk of state.tasks) {
      if (!tk.project_id) continue;
      taskProjectMap.set(tk.id, tk.project_id);
      const m = map.get(tk.project_id);
      if (!m) continue;
      m.statusCounts[tk.status] += 1;
      if (tk.status !== 'done' && tk.status !== 'archived') {
        m.activeCount += 1;
      }
      if (tk.updated_at && tk.updated_at > m.lastActivityAt) {
        m.lastActivityAt = tk.updated_at;
      }
    }

    for (const sess of state.sessions) {
      const boundTids = sessionBoundTaskIds(sess);
      if (boundTids.length === 0) continue;
      const ts = sess.last_active_at || sess.updated_at;
      if (!ts) continue;
      for (const tid of boundTids) {
        const pid = taskProjectMap.get(tid);
        if (!pid) continue;
        const m = map.get(pid);
        if (m && ts > m.lastActivityAt) {
          m.lastActivityAt = ts;
        }
      }
    }

    for (const m of map.values()) {
      m.attentionScore =
        m.statusCounts.attention * 1000 +
        m.statusCounts.in_progress * 50 +
        m.statusCounts.blocked * 25 +
        m.statusCounts.in_review * 10 +
        m.statusCounts.backlog;
    }

    return map;
  }, [state.projects, state.tasks, state.sessions]);

  const sortedProjects = useMemo(() => {
    const q = projectQuery.trim().toLowerCase();
    const list = q
      ? state.projects.filter((p) => p.name.toLowerCase().includes(q))
      : [...state.projects];

    return list.sort((a, b) => {
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      const ma = projectMetrics.get(a.id);
      const mb = projectMetrics.get(b.id);
      switch (projectSort) {
        case 'recent': {
          const cmp = (mb?.lastActivityAt ?? '').localeCompare(ma?.lastActivityAt ?? '');
          return cmp !== 0 ? cmp : a.name.localeCompare(b.name);
        }
        case 'activeCount': {
          const cmp = (mb?.activeCount ?? 0) - (ma?.activeCount ?? 0);
          if (cmp !== 0) return cmp;
          const rec = (mb?.lastActivityAt ?? '').localeCompare(ma?.lastActivityAt ?? '');
          return rec !== 0 ? rec : a.name.localeCompare(b.name);
        }
        case 'attentionFirst': {
          const cmp = (mb?.attentionScore ?? 0) - (ma?.attentionScore ?? 0);
          if (cmp !== 0) return cmp;
          const rec = (mb?.lastActivityAt ?? '').localeCompare(ma?.lastActivityAt ?? '');
          return rec !== 0 ? rec : a.name.localeCompare(b.name);
        }
        case 'name':
        default:
          return a.name.localeCompare(b.name);
      }
    });
  }, [state.projects, projectQuery, projectSort, projectMetrics]);

  const cycleAppearance = () => {
    const order: AppAppearance[] = ['dark', 'light', 'system'];
    const idx = order.indexOf(state.appearance);
    onChangeAppearance(order[(idx + 1) % order.length]);
  };

  const isScopeActive = (scope: ProjectScope): boolean => {
    if (navSection !== 'tasks') return false;
    if (scope.kind !== projectScope.kind) return false;
    if (scope.kind === 'project' && projectScope.kind === 'project') {
      return scope.projectId === projectScope.projectId;
    }
    return true;
  };

  const inboxActiveCount = nonArchivedTasks.filter((tk) => !tk.project_id).length;

  const isGlobalMetricActive = (st: TaskStatus) =>
    navSection === 'tasks' && projectScope.kind === 'all' && selectedStatuses.includes(st);

  return (
    <aside
      style={{ width: 'var(--sidebar-w, 248px)' }}
      className="flex h-full shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-rail)]"
    >
      {/* Top 48px header: on macOS leave 78px safe zone for traffic lights; on Windows native titlebar sits above */}
      <div
        onMouseDown={(e) => {
          if (!isMacPlatform(state.platform)) return;
          if ((e.target as HTMLElement).closest('button')) return;
          void tetherBridge.startWindowDrag();
        }}
        className={`flex h-[48px] shrink-0 items-center justify-between border-b border-[var(--border-subtle)] pr-3 ${
          isMacPlatform(state.platform) ? 'pl-[78px]' : 'pl-3.5'
        }`}
      >
        <div className="flex min-w-0 items-center gap-2">
          <TetherLogo size={18} />
          <span className="truncate text-[13.5px] font-semibold tracking-tight text-[var(--text-primary)]">
            Tether
          </span>
        </div>
        <motion.button
          whileTap={{ scale: 0.94 }}
          type="button"
          onClick={onOpenQuickAdd}
          title={(() => {
            const acc = state.shortcuts?.quick_add ?? defaultShortcutConfig(state.platform).quick_add;
            const formatted = formatShortcutDisplay(acc, state.platform);
            return formatted ? `${t(lang, 'nav.quick_add')} (${formatted})` : t(lang, 'nav.quick_add');
          })()}
          className="flex h-6.5 w-6.5 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] shadow-2xs transition hover:border-[var(--accent-border)] hover:text-[var(--accent-fg)]"
        >
          <Plus className="h-3.5 w-3.5" />
        </motion.button>
      </div>

      {/* Quiet Numeric Global Pulse Bar — click to toggle status filter (multi-select) */}
      <div className="px-2.5 pt-2.5 pb-1.5">
        {(() => {
          const blockedCount = state.counts.blocked ?? 0;
          const metrics = [
            {
              status: 'attention' as TaskStatus,
              count: state.counts.attention,
              numColor: 'text-amber-600 dark:text-amber-400',
              label: t(lang, 'popover.attention'),
            },
            {
              status: 'in_progress' as TaskStatus,
              count: state.counts.running,
              numColor: 'text-blue-600 dark:text-blue-400',
              label: t(lang, 'popover.running'),
            },
            ...(blockedCount > 0 || selectedStatuses.includes('blocked')
              ? [
                  {
                    status: 'blocked' as TaskStatus,
                    count: blockedCount,
                    numColor: 'text-violet-600 dark:text-violet-400',
                    label: t(lang, 'popover.blocked'),
                  },
                ]
              : []),
            {
              status: 'in_review' as TaskStatus,
              count: state.counts.in_review,
              numColor: 'text-emerald-600 dark:text-emerald-400',
              label: t(lang, 'popover.in_review'),
            },
          ];
          return (
            <div
              className={`grid ${
                metrics.length === 4 ? 'grid-cols-4' : 'grid-cols-3'
              } divide-x divide-[var(--border-subtle)] overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] shadow-2xs`}
            >
              {metrics.map((metric) => {
                const active = isGlobalMetricActive(metric.status);
                return (
                  <button
                    key={metric.status}
                    type="button"
                    onClick={() => onToggleGlobalStatus(metric.status)}
                    className={`relative flex flex-col items-center py-1.5 transition ${
                      active ? 'bg-[var(--accent-soft)]' : 'hover:bg-[var(--bg-hover)]'
                    }`}
                  >
                    <span
                      className={`font-mono text-[13px] font-semibold leading-tight tabular-nums ${
                        metric.count > 0 ? metric.numColor : 'text-[var(--text-muted)]/60'
                      }`}
                    >
                      {metric.count}
                    </span>
                    <span className="mt-0.5 text-[10px] font-medium text-[var(--text-muted)]">
                      {metric.label}
                    </span>
                    {active && (
                      <span className="absolute inset-x-2 bottom-0 h-[2px] rounded-full bg-[var(--accent)]" />
                    )}
                  </button>
                );
              })}
            </div>
          );
        })()}
      </div>

      {/* Primary Scrollable Navigation */}
      <nav className="flex-1 overflow-y-auto px-2 py-1.5 space-y-3">
        {/* Top Scope Items: All Projects & Inbox (Single-select navigation) */}
        <div className="space-y-0.5">
          {(
            [
              {
                key: 'all',
                scope: { kind: 'all' } as ProjectScope,
                label: t(lang, 'nav.all_projects'),
                icon: <Layers className="h-[14.5px] w-[14.5px]" />,
                count: nonArchivedTasks.length,
              },
              {
                key: 'inbox',
                scope: { kind: 'inbox' } as ProjectScope,
                label: t(lang, 'nav.inbox'),
                icon: <Inbox className="h-[14.5px] w-[14.5px]" />,
                count: inboxActiveCount,
              },
            ] as const
          ).map((item) => {
            const active = isScopeActive(item.scope);
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => onSelectScope(item.scope)}
                className={`relative flex w-full items-center justify-between rounded-lg px-2.5 py-[6.5px] text-[13px] transition ${
                  active
                    ? 'font-semibold text-[var(--accent-fg)]'
                    : 'font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                }`}
              >
                {active && (
                  <motion.span
                    layoutId="sidebar-scope-pill"
                    transition={SPRING_PILL}
                    className="absolute inset-0 rounded-lg bg-[var(--accent-soft)]"
                  />
                )}
                <span className="relative z-10 flex items-center gap-2 truncate">
                  <span className={active ? 'text-[var(--accent)]' : 'text-[var(--text-muted)]'}>
                    {item.icon}
                  </span>
                  <span className="truncate">{item.label}</span>
                </span>
                {item.count > 0 && (
                  <span
                    className={`relative z-10 font-mono text-[11px] font-medium tabular-nums ${
                      active ? 'text-[var(--accent-fg)]' : 'text-[var(--text-muted)]'
                    }`}
                  >
                    {item.count}
                  </span>
                )}
              </button>
            );
          })}
        </div>

        {/* Clean Single-Row Projects List — single-select, sortable, searchable */}
        <div>
          <div className="mb-1 flex items-center justify-between gap-1 px-2">
            <div className="flex min-w-0 items-center gap-1.5">
              <span className="text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                {t(lang, 'nav.section.projects')}
              </span>
              <span className="font-mono text-[10px] tabular-nums text-[var(--text-muted)]/80">
                {projectQuery.trim()
                  ? `${sortedProjects.length}/${state.projects.length}`
                  : state.projects.length}
              </span>
            </div>

            <div className="flex shrink-0 items-center gap-0.5">
              {/* Project Sort Popover */}
              <div ref={sortMenuRef} className="relative">
                <button
                  type="button"
                  onClick={() => setSortMenuOpen((v) => !v)}
                  title={t(lang, `nav.project_sort.${projectSort}`)}
                  className={`inline-flex h-5 w-5 items-center justify-center rounded-md transition ${
                    sortMenuOpen || projectSort !== 'recent'
                      ? 'bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                      : 'text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  <ArrowUpDown className="h-3 w-3" />
                </button>
                {sortMenuOpen && (
                  <div className="absolute right-0 top-6 z-40 w-[148px] overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-1 shadow-lg">
                    {PROJECT_SORT_OPTIONS.map((opt) => {
                      const active = projectSort === opt;
                      return (
                        <button
                          key={opt}
                          type="button"
                          onClick={() => {
                            onChangeProjectSort(opt);
                            setSortMenuOpen(false);
                          }}
                          className={`flex w-full items-center justify-between rounded-lg px-2 py-1.5 text-left text-[11.5px] transition ${
                            active
                              ? 'bg-[var(--accent-soft)] font-semibold text-[var(--accent-fg)]'
                              : 'font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                          }`}
                        >
                          <span className="truncate">{t(lang, `nav.project_sort.${opt}`)}</span>
                          {active && <Check className="h-3 w-3 shrink-0 text-[var(--accent)]" />}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>

              {/* Quick Project Search Toggle */}
              <button
                type="button"
                onClick={() => {
                  if (showProjectSearch) {
                    setProjectQuery('');
                    setShowProjectSearch(false);
                  } else {
                    setShowProjectSearch(true);
                  }
                }}
                title={t(lang, 'nav.projects_search')}
                className={`inline-flex h-5 w-5 items-center justify-center rounded-md transition ${
                  showProjectSearch || projectQuery
                    ? 'bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                    : 'text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                }`}
              >
                <Search className="h-3 w-3" />
              </button>

              {/* New Project */}
              <motion.button
                whileTap={{ scale: 0.92 }}
                type="button"
                onClick={onOpenNewProject}
                title={t(lang, 'nav.new_project')}
                className="inline-flex h-5 w-5 items-center justify-center rounded-md text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                <FolderPlus className="h-3.5 w-3.5" />
              </motion.button>
            </div>
          </div>

          {showProjectSearch && (
            <div className="mb-1.5 px-1">
              <div className="relative flex items-center">
                <Search className="pointer-events-none absolute left-2 h-3 w-3 text-[var(--text-muted)]" />
                <input
                  ref={projectSearchRef}
                  type="text"
                  value={projectQuery}
                  onChange={(e) => setProjectQuery(e.target.value)}
                  onKeyDown={(e) => {
                    if (isImeComposingEvent(e)) return;
                    if (e.key === 'Escape') {
                      setProjectQuery('');
                      setShowProjectSearch(false);
                    }
                  }}
                  placeholder={t(lang, 'nav.projects_search')}
                  className="h-7 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-6.5 pr-6 text-[11.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                />
                {projectQuery && (
                  <button
                    type="button"
                    onClick={() => setProjectQuery('')}
                    className="absolute right-1.5 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                  >
                    <X className="h-3 w-3" />
                  </button>
                )}
              </div>
            </div>
          )}

          {state.projects.length === 0 ? (
            <div className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)]/50 p-3.5 text-center">
              <p className="text-[12px] text-[var(--text-muted)]">{t(lang, 'nav.no_projects')}</p>
              <button
                type="button"
                onClick={onOpenNewProject}
                className="mt-2 inline-flex items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--accent-border)] hover:text-[var(--accent-fg)]"
              >
                <Plus className="h-3 w-3" />
                {t(lang, 'nav.create_first_project')}
              </button>
            </div>
          ) : sortedProjects.length === 0 ? (
            <div className="px-2.5 py-3 text-center text-[11.5px] text-[var(--text-muted)]">
              {t(lang, 'nav.projects_no_match')}
            </div>
          ) : (
            <div className="space-y-0.5">
              {sortedProjects.map((project) => {
                const active = isScopeActive({ kind: 'project', projectId: project.id });
                const metrics = projectMetrics.get(project.id);
                const statusCounts: Record<TaskStatus, number> = metrics?.statusCounts ?? {
                  backlog: 0,
                  attention: 0,
                  in_progress: 0,
                  blocked: 0,
                  in_review: 0,
                  done: 0,
                  archived: 0,
                };
                const orderedEnabled = ALL_SIDEBAR_STATUS_ORDER.filter((st) =>
                  visibleStatuses.includes(st)
                );
                const displayedBadges = orderedEnabled.filter(
                  (st) => showZeroCounts || statusCounts[st] > 0
                );
                const color = resolveProjectColor(project.color_or_icon);

                const statusTooltip = ALL_SIDEBAR_STATUS_ORDER.filter((st) => statusCounts[st] > 0)
                  .map((st) => `${statusLabel(lang, st)} ${statusCounts[st]}`)
                  .join(' · ');

                return (
                  <div
                    key={project.id}
                    data-project-id={project.id}
                    data-selected={active ? 'true' : 'false'}
                    className={`group relative flex items-center rounded-lg transition-colors ${
                      active
                        ? 'bg-[var(--accent-soft)]'
                        : 'hover:bg-[var(--bg-hover)]'
                    }`}
                  >
                    {active && (
                      <motion.span
                        layoutId="sidebar-project-accent"
                        transition={SPRING_PILL}
                        className="absolute left-0 top-1.5 bottom-1.5 w-[2.5px] rounded-r-full bg-[var(--accent)]"
                      />
                    )}
                    <button
                      type="button"
                      onClick={() => onSelectScope({ kind: 'project', projectId: project.id })}
                      onDoubleClick={() => onEditProject(project)}
                      title={`${project.name}${statusTooltip ? ` (${statusTooltip})` : ''}`}
                      className="flex min-w-0 flex-1 items-center justify-between gap-1.5 px-2.5 py-[6.5px] text-left"
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        <span
                          className="h-[6px] w-[6px] shrink-0 rounded-full opacity-80"
                          style={{ backgroundColor: active ? 'var(--accent)' : color }}
                        />
                        <span
                          className={`truncate text-[12.5px] leading-snug ${
                            active
                              ? 'font-semibold text-[var(--accent-fg)]'
                              : 'font-medium text-[var(--text-primary)]/85 group-hover:text-[var(--text-primary)]'
                          }`}
                        >
                          {project.name}
                        </span>
                        {project.pinned && (
                          <Pin className="h-2.5 w-2.5 shrink-0 text-[var(--accent)]/70" />
                        )}
                      </span>

                      {/* Color-coded per-status numeric badges (configurable in Settings) */}
                      {displayedBadges.length > 0 && (
                        <span className="flex shrink-0 items-center gap-1 font-mono text-[10.5px] tabular-nums group-hover:hidden">
                          {displayedBadges.map((st) => {
                            const count = statusCounts[st];
                            return (
                              <span
                                key={st}
                                title={`${statusLabel(lang, st)}: ${count}`}
                                className={`rounded px-1 py-[0.5px] font-semibold ${SIDEBAR_STATUS_CHIP_STYLE[st]} ${
                                  count === 0 ? 'opacity-35' : ''
                                }`}
                              >
                                {count}
                              </span>
                            );
                          })}
                        </span>
                      )}
                    </button>

                    {/* Compact floating action capsule on hover */}
                    <div className="pointer-events-none absolute right-1.5 flex translate-x-0.5 items-center gap-0.5 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-0.5 opacity-0 shadow-xs transition-all duration-150 group-hover:pointer-events-auto group-hover:translate-x-0 group-hover:opacity-100">
                      <button
                        type="button"
                        onClick={() => onEditProject(project)}
                        title={t(lang, 'toolbar.edit_project')}
                        className="rounded p-1 text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                      >
                        <Pencil className="h-3 w-3" />
                      </button>
                      <button
                        type="button"
                        onClick={() => onTogglePin(project)}
                        title={project.pinned ? t(lang, 'project.unpin') : t(lang, 'project.pin')}
                        className={`rounded p-1 transition hover:bg-[var(--bg-hover)] ${
                          project.pinned
                            ? 'text-[var(--accent)]'
                            : 'text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                        }`}
                      >
                        <Pin className="h-3 w-3" />
                      </button>
                      <button
                        type="button"
                        onClick={() => onDeleteProject(project)}
                        title={t(lang, 'detail.delete')}
                        className="rounded p-1 text-[var(--text-muted)] transition hover:bg-rose-500/12 hover:text-rose-500"
                      >
                        <Trash2 className="h-3 w-3" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </nav>

      {/* Docked Workspace Section (Wild Sessions & Settings) */}
      <div className="border-t border-[var(--border-subtle)] px-2 py-1.5 space-y-0.5">
        <button
          type="button"
          onClick={() => onSelectSection('wildSessions')}
          className={`relative flex w-full items-center justify-between rounded-lg px-2.5 py-[6px] text-[12.5px] transition ${
            navSection === 'wildSessions'
              ? 'font-semibold text-[var(--accent-fg)]'
              : 'font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
          }`}
        >
          {navSection === 'wildSessions' && (
            <motion.span
              layoutId="sidebar-workspace-pill"
              transition={SPRING_PILL}
              className="absolute inset-0 rounded-lg bg-[var(--accent-soft)]"
            />
          )}
          <span className="relative z-10 flex items-center gap-2 truncate">
            <Radar
              className={`h-[14px] w-[14px] ${
                navSection === 'wildSessions' ? 'text-[var(--accent)]' : 'text-[var(--text-muted)]'
              }`}
            />
            <span className="truncate">{t(lang, 'nav.wild_sessions')}</span>
          </span>
          {state.wild_sessions.length > 0 && (
            <span className="relative z-10 font-mono text-[11px] font-medium tabular-nums text-[var(--text-muted)]">
              {state.wild_sessions.length}
            </span>
          )}
        </button>

        <button
          type="button"
          onClick={() => onSelectSection('settings')}
          className={`relative flex w-full items-center justify-between rounded-lg px-2.5 py-[6px] text-[12.5px] transition ${
            navSection === 'settings'
              ? 'font-semibold text-[var(--accent-fg)]'
              : 'font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
          }`}
        >
          {navSection === 'settings' && (
            <motion.span
              layoutId="sidebar-workspace-pill"
              transition={SPRING_PILL}
              className="absolute inset-0 rounded-lg bg-[var(--accent-soft)]"
            />
          )}
          <span className="relative z-10 flex items-center gap-2 truncate">
            <Settings
              className={`h-[14px] w-[14px] ${
                navSection === 'settings' ? 'text-[var(--accent)]' : 'text-[var(--text-muted)]'
              }`}
            />
            <span className="truncate">{t(lang, 'nav.settings')}</span>
          </span>
        </button>
      </div>

      {/* Compact Utility Footer */}
      <div className="flex items-center justify-between gap-2 border-t border-[var(--border-subtle)] px-2.5 py-2">
        <div className="flex items-center rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-0.5 text-[11px] font-medium">
          {(
            [
              { id: 'zh-Hans' as AppLanguage, label: '中' },
              { id: 'en' as AppLanguage, label: 'EN' },
            ] as const
          ).map((item) => {
            const active = lang === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => onChangeLanguage(item.id)}
                className={`relative rounded px-2 py-0.5 transition ${
                  active ? 'text-[var(--accent-fg)] font-semibold' : 'text-[var(--text-muted)] hover:text-[var(--text-primary)]'
                }`}
              >
                {active && (
                  <motion.span
                    layoutId="sidebar-lang-pill"
                    transition={SPRING_PILL}
                    className="absolute inset-0 rounded bg-[var(--accent-soft)]"
                  />
                )}
                <span className="relative z-10">{item.label}</span>
              </button>
            );
          })}
        </div>

        <motion.button
          whileTap={{ scale: 0.95 }}
          type="button"
          onClick={cycleAppearance}
          title={t(lang, `settings.theme.${state.appearance}`)}
          className="inline-flex items-center gap-1.5 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
        >
          {state.appearance === 'dark' ? (
            <Moon className="h-3.5 w-3.5" />
          ) : state.appearance === 'light' ? (
            <Sun className="h-3.5 w-3.5" />
          ) : (
            <Monitor className="h-3.5 w-3.5" />
          )}
          <span>{t(lang, `settings.theme.${state.appearance}`)}</span>
        </motion.button>
      </div>
    </aside>
  );
};
