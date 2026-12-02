import React, { useEffect, useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  Link2,
  PlusCircle,
  Radar,
  RefreshCw,
  Search,
  X,
} from 'lucide-react';
import type {
  AgentSession,
  AgentType,
  AppStatePayload,
  SessionState,
  SortDirection,
  TaskPriority,
  WildSessionSortOption,
} from '../types';
import { sessionStateLabel, t } from '../i18n';
import { AgentBadge, cleanDisplayHint, EmptyIconCircle, EnvBadge, resolveProjectColor, SessionStateBadge } from './Badges';
import { SearchableSelect } from './SearchableSelect';
import { tetherBridge } from '../bridge';
import { EASE_SWIFT, SPRING_MODAL, SPRING_PILL } from '../motion';

const SESSION_STATE_RANK: Record<SessionState, number> = {
  waiting_input: 0,
  failed: 1,
  running: 2,
  blocked: 3,
  queued: 4,
  turn_done: 5,
  closed: 6,
};

const WILD_STATE_OPTIONS: SessionState[] = ['waiting_input', 'running', 'blocked', 'turn_done', 'failed'];

function readWildSort(): WildSessionSortOption {
  try {
    const raw = window.localStorage.getItem('tether.wildSort');
    if (raw === 'recent' || raw === 'state' || raw === 'title' || raw === 'workspace') return raw;
  } catch {
    // ignore
  }
  return 'recent';
}

interface WildSessionsViewProps {
  state: AppStatePayload;
  onRefresh: () => void;
  onBind: (session: AgentSession, taskId: string, label?: string) => void;
  onConvert: (params: {
    sessionId: string;
    title: string;
    projectId?: string | null;
    priority: TaskPriority;
  }) => void;
}

export const WildSessionsView: React.FC<WildSessionsViewProps> = ({
  state,
  onRefresh,
  onBind,
  onConvert,
}) => {
  const lang = state.language;
  const [query, setQuery] = useState('');
  const [agentFilter, setAgentFilter] = useState<'all' | AgentType>('all');
  const [envFilter, setEnvFilter] = useState<'all' | 'local' | 'ssh'>('all');
  const [stateFilter, setStateFilter] = useState<'all' | SessionState>('all');
  const [sortBy, setSortBy] = useState<WildSessionSortOption>(readWildSort);
  const [sortDir, setSortDir] = useState<SortDirection>(() => (readWildSort() === 'recent' ? 'desc' : 'asc'));
  const [pageSize, setPageSize] = useState(40);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.wildSort', sortBy);
    } catch {
      // ignore
    }
  }, [sortBy]);

  const [bindModalSession, setBindModalSession] = useState<AgentSession | null>(null);
  const [selectedBindTaskId, setSelectedBindTaskId] = useState('');
  const [bindLabel, setBindLabel] = useState('');

  const [convertModalSession, setConvertModalSession] = useState<AgentSession | null>(null);
  const [convertTitle, setConvertTitle] = useState('');
  const [convertProjectId, setConvertProjectId] = useState('');
  const [convertPriority, setConvertPriority] = useState<TaskPriority>('p2');

  const activeTasks = useMemo(
    () => state.tasks.filter((tk) => tk.status !== 'archived' && tk.status !== 'done'),
    [state.tasks]
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = state.wild_sessions.filter((s) => {
      if (agentFilter !== 'all' && s.agent_type !== agentFilter) return false;
      const isSsh = s.environment_mode === 'client_ssh' || Boolean(s.ssh_host);
      if (envFilter === 'ssh' && !isSsh) return false;
      if (envFilter === 'local' && isSsh) return false;
      if (stateFilter !== 'all' && s.state !== stateFilter) return false;
      if (!q) return true;
      return (
        s.external_session_id.toLowerCase().includes(q) ||
        s.label.toLowerCase().includes(q) ||
        s.last_hint.toLowerCase().includes(q) ||
        (s.workspace_path ?? '').toLowerCase().includes(q) ||
        (s.ssh_host ?? '').toLowerCase().includes(q)
      );
    });
    const dir = sortDir === 'asc' ? 1 : -1;
    return [...list].sort((a, b) => {
      switch (sortBy) {
        case 'recent':
          return (a.last_active_at || a.updated_at).localeCompare(b.last_active_at || b.updated_at) * dir;
        case 'state': {
          const d = (SESSION_STATE_RANK[a.state] ?? 9) - (SESSION_STATE_RANK[b.state] ?? 9);
          return d !== 0 ? d * dir : b.last_active_at.localeCompare(a.last_active_at);
        }
        case 'title':
          return (a.label || a.external_session_id).localeCompare(b.label || b.external_session_id) * dir;
        case 'workspace':
          return (a.workspace_path ?? '').localeCompare(b.workspace_path ?? '') * dir;
      }
    });
  }, [state.wild_sessions, query, agentFilter, envFilter, stateFilter, sortBy, sortDir]);

  const visible = filtered.slice(0, pageSize);

  const openBindModal = (session: AgentSession) => {
    setBindModalSession(session);
    setSelectedBindTaskId(activeTasks[0]?.id ?? state.tasks[0]?.id ?? '');
    setBindLabel(session.label || '');
  };

  const openConvertModal = (session: AgentSession) => {
    setConvertModalSession(session);
    setConvertTitle(session.label || session.last_hint.slice(0, 60) || session.external_session_id);
    setConvertProjectId('');
    setConvertPriority('p2');
  };

  return (
    <section className="flex h-full min-w-0 flex-1 flex-col bg-[var(--bg-canvas)]">
      {/* Header */}
      <header
        onMouseDown={(e) => {
          if ((e.target as HTMLElement).closest('button, input, select')) return;
          void tetherBridge.startWindowDrag();
        }}
        className="flex h-[48px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-5"
      >
        <div className="flex items-center gap-2.5">
          <Radar className="h-4.5 w-4.5 text-[var(--accent)]" />
          <h1 className="text-[15px] font-semibold tracking-tight text-[var(--text-primary)]">
            {t(lang, 'wild.title')}
          </h1>
          <span className="rounded-full bg-[var(--bg-elevated)] px-2 py-0.5 font-mono text-[11px] font-medium tabular-nums text-[var(--text-secondary)]">
            {filtered.length}
          </span>
        </div>

        <button
          type="button"
          disabled={state.is_refreshing_wild_sessions}
          onClick={onRefresh}
          className="inline-flex h-7.5 items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 text-[12px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-50"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${state.is_refreshing_wild_sessions ? 'animate-spin' : ''}`} />
          {t(lang, 'wild.refresh')}
        </button>
      </header>

      {/* Filter & Sort Sub-bar */}
      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-5 py-2">
        <div className="relative flex min-w-[180px] flex-1 items-center">
          <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t(lang, 'wild.search')}
            className="h-7.5 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] pl-8 pr-7 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
          />
          {query && (
            <button
              type="button"
              onClick={() => setQuery('')}
              className="absolute right-2 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          )}
        </div>

        <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5 text-[11px] font-medium">
          {(['all', 'antigravity', 'codex'] as const).map((a) => {
            const active = agentFilter === a;
            return (
              <button
                key={a}
                type="button"
                onClick={() => setAgentFilter(a)}
                className={`relative rounded-md px-2 py-1 transition ${
                  active ? 'font-semibold text-[var(--accent-fg)]' : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {active && (
                  <motion.span
                    layoutId="wild-agent-pill"
                    transition={SPRING_PILL}
                    className="absolute inset-0 rounded-md bg-[var(--bg-surface)] shadow-2xs ring-1 ring-[var(--border-subtle)]"
                  />
                )}
                <span className="relative z-10">
                  {a === 'all' ? t(lang, 'wild.filter.all') : a === 'antigravity' ? 'Antigravity' : 'Codex'}
                </span>
              </button>
            );
          })}
        </div>

        <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5 text-[11px] font-medium">
          {(['all', 'local', 'ssh'] as const).map((env) => {
            const active = envFilter === env;
            return (
              <button
                key={env}
                type="button"
                onClick={() => setEnvFilter(env)}
                className={`relative rounded-md px-2 py-1 transition ${
                  active ? 'font-semibold text-[var(--accent-fg)]' : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                }`}
              >
                {active && (
                  <motion.span
                    layoutId="wild-env-pill"
                    transition={SPRING_PILL}
                    className="absolute inset-0 rounded-md bg-[var(--bg-surface)] shadow-2xs ring-1 ring-[var(--border-subtle)]"
                  />
                )}
                <span className="relative z-10">{t(lang, `wild.env.${env}`)}</span>
              </button>
            );
          })}
        </div>

        {/* State Filter */}
        <div className="relative shrink-0">
          <select
            value={stateFilter}
            onChange={(e) => setStateFilter(e.target.value as 'all' | SessionState)}
            className="h-7.5 appearance-none rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] pl-2.5 pr-7 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] focus:border-[var(--accent-border)] focus:outline-none"
          >
            <option value="all">{t(lang, 'wild.state.all')}</option>
            {WILD_STATE_OPTIONS.map((st) => (
              <option key={st} value={st}>
                {sessionStateLabel(lang, st)}
              </option>
            ))}
          </select>
          <ChevronDown className="pointer-events-none absolute right-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]" />
        </div>

        {/* Sort + Direction */}
        <div className="inline-flex h-7.5 shrink-0 items-center overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] transition hover:border-[var(--border-strong)]">
          <div className="relative flex h-full items-center">
            <select
              value={sortBy}
              onChange={(e) => {
                const next = e.target.value as WildSessionSortOption;
                setSortBy(next);
                setSortDir(next === 'recent' ? 'desc' : 'asc');
              }}
              className="h-full appearance-none border-0 bg-transparent pl-2.5 pr-6.5 text-[11.5px] font-medium text-[var(--text-secondary)] focus:outline-none"
            >
              <option value="recent">{t(lang, 'wild.sort.recent')}</option>
              <option value="state">{t(lang, 'wild.sort.state')}</option>
              <option value="title">{t(lang, 'wild.sort.title')}</option>
              <option value="workspace">{t(lang, 'wild.sort.workspace')}</option>
            </select>
            <ChevronDown className="pointer-events-none absolute right-1.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
          </div>
          <button
            type="button"
            onClick={() => setSortDir((d) => (d === 'asc' ? 'desc' : 'asc'))}
            title={t(lang, sortDir === 'asc' ? 'toolbar.sort.asc' : 'toolbar.sort.desc')}
            className="flex h-full w-7 items-center justify-center border-l border-[var(--border-subtle)] text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            {sortDir === 'asc' ? <ArrowUp className="h-3.5 w-3.5" /> : <ArrowDown className="h-3.5 w-3.5" />}
          </button>
        </div>
      </div>

      {/* Body */}
      {filtered.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
          <EmptyIconCircle icon={<Radar className="h-5 w-5" />} />
          <h2 className="text-[15px] font-semibold text-[var(--text-primary)]">{t(lang, 'empty.wild.title')}</h2>
          <p className="mt-1 max-w-[340px] text-[12.5px] text-[var(--text-muted)]">{t(lang, 'empty.wild.subtitle')}</p>
        </div>
      ) : (
        <div className="flex-1 overflow-y-auto p-5">
          <p className="mb-3 text-[12px] text-[var(--text-muted)]">{t(lang, 'wild.subtitle')}</p>
          <div className="grid grid-cols-1 gap-2.5 lg:grid-cols-2">
            {visible.map((session) => (
              <div
                key={session.id}
                className="flex flex-col justify-between rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3.5 transition hover:border-[var(--border-strong)]"
              >
                <div>
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <AgentBadge agent={session.agent_type} />
                      <EnvBadge mode={session.environment_mode} sshHost={session.ssh_host} />
                    </div>
                    <SessionStateBadge lang={lang} state={session.state} />
                  </div>

                  <div className="mt-2 truncate text-[13.5px] font-semibold text-[var(--text-primary)]">
                    {session.label || session.external_session_id}
                  </div>
                  {cleanDisplayHint(session.last_hint) && (
                    <p className="mt-1 line-clamp-2 text-[12px] leading-relaxed text-[var(--text-secondary)]">
                      {cleanDisplayHint(session.last_hint)}
                    </p>
                  )}
                  <div className="mt-2 truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                    {session.workspace_path || session.external_session_id}
                  </div>
                </div>

                <div className="mt-3 flex items-center justify-end gap-2 border-t border-[var(--border-subtle)] pt-2.5">
                  <button
                    type="button"
                    disabled={state.tasks.length === 0}
                    onClick={() => openBindModal(session)}
                    className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-40"
                  >
                    <Link2 className="h-3 w-3" />
                    {t(lang, 'wild.bind_existing')}
                  </button>
                  <button
                    type="button"
                    onClick={() => openConvertModal(session)}
                    className="inline-flex items-center gap-1 rounded-lg btn-primary px-2.5 py-1 text-[11.5px] font-medium"
                  >
                    <PlusCircle className="h-3 w-3" />
                    {t(lang, 'wild.convert_todo')}
                  </button>
                </div>
              </div>
            ))}
          </div>

          {filtered.length > visible.length && (
            <div className="mt-4 flex flex-col items-center gap-2">
              <span className="text-[11.5px] text-[var(--text-muted)] tabular-nums">
                {t(lang, 'wild.showing_of', { shown: visible.length, total: filtered.length })}
              </span>
              <button
                type="button"
                onClick={() => setPageSize((n) => n + 40)}
                className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-1.5 text-[12px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)]"
              >
                {t(lang, 'wild.show_more')}
              </button>
            </div>
          )}
        </div>
      )}

      {/* Bind Modal */}
      <AnimatePresence>
      {bindModalSession && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.14, ease: EASE_SWIFT }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-xs p-4"
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.96, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.97, y: 6 }}
            transition={SPRING_MODAL}
            className="w-full max-w-[420px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-5 shadow-2xl"
          >
            <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
              {t(lang, 'wild.bind_modal_title')}
            </h3>
            <div className="mt-3 space-y-3">
              <div>
                <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                  {t(lang, 'wild.select_task')}
                </label>
                <SearchableSelect
                  size="md"
                  value={selectedBindTaskId}
                  placeholder={t(lang, 'wild.select_task')}
                  searchPlaceholder={t(lang, 'select.search_task')}
                  emptyText={t(lang, 'select.no_matches')}
                  options={state.tasks.map((tk) => {
                    const proj = tk.project_id
                      ? state.projects.find((p) => p.id === tk.project_id)
                      : undefined;
                    return {
                      value: tk.id,
                      label: tk.title,
                      sublabel: proj?.name,
                      dotColor: proj ? resolveProjectColor(proj.color_or_icon) : undefined,
                      keywords: `${tk.tags.join(' ')} ${proj?.name ?? ''}`,
                    };
                  })}
                  onChange={setSelectedBindTaskId}
                />
              </div>
              <div>
                <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                  {t(lang, 'wild.session_label')}
                </label>
                <input
                  type="text"
                  value={bindLabel}
                  onChange={(e) => setBindLabel(e.target.value)}
                  className="h-9 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[13px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
                />
              </div>
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setBindModalSession(null)}
                className="rounded-lg border border-[var(--border-subtle)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              >
                {t(lang, 'dispatch.cancel')}
              </button>
              <button
                type="button"
                disabled={!selectedBindTaskId}
                onClick={() => {
                  onBind(bindModalSession, selectedBindTaskId, bindLabel.trim() || undefined);
                  setBindModalSession(null);
                }}
                className="rounded-lg btn-primary px-3.5 py-1.5 text-[12.5px] font-medium"
              >
                {t(lang, 'wild.bind_existing')}
              </button>
            </div>
          </motion.div>
        </motion.div>
      )}
      </AnimatePresence>

      {/* Convert to TODO Modal */}
      <AnimatePresence>
      {convertModalSession && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.14, ease: EASE_SWIFT }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-xs p-4"
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.96, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.97, y: 6 }}
            transition={SPRING_MODAL}
            className="w-full max-w-[420px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-5 shadow-2xl"
          >
            <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
              {t(lang, 'wild.convert_modal_title')}
            </h3>
            <div className="mt-3 space-y-3">
              <div>
                <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                  {t(lang, 'wild.todo_title')}
                </label>
                <input
                  type="text"
                  value={convertTitle}
                  onChange={(e) => setConvertTitle(e.target.value)}
                  className="h-9 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[13px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
                />
              </div>
              <div className="grid grid-cols-2 gap-2.5">
                <div>
                  <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                    {t(lang, 'detail.project')}
                  </label>
                  <SearchableSelect
                    size="md"
                    value={convertProjectId}
                    placeholder={t(lang, 'nav.inbox')}
                    searchPlaceholder={t(lang, 'select.search_project')}
                    emptyText={t(lang, 'select.no_matches')}
                    options={[
                      { value: '', label: t(lang, 'nav.inbox') },
                      ...state.projects.map((p) => ({
                        value: p.id,
                        label: p.name,
                        dotColor: resolveProjectColor(p.color_or_icon),
                      })),
                    ]}
                    onChange={setConvertProjectId}
                  />
                </div>
                <div>
                  <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                    {t(lang, 'detail.priority')}
                  </label>
                  <select
                    value={convertPriority}
                    onChange={(e) => setConvertPriority(e.target.value as TaskPriority)}
                    className="h-9 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12.5px] text-[var(--text-primary)]"
                  >
                    {(['p0', 'p1', 'p2', 'p3'] as TaskPriority[]).map((p) => (
                      <option key={p} value={p}>
                        {t(lang, `priority.${p}`)}
                      </option>
                    ))}
                  </select>
                </div>
              </div>
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setConvertModalSession(null)}
                className="rounded-lg border border-[var(--border-subtle)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--text-secondary)]"
              >
                {t(lang, 'dispatch.cancel')}
              </button>
              <button
                type="button"
                disabled={!convertTitle.trim()}
                onClick={() => {
                  onConvert({
                    sessionId: convertModalSession.id,
                    title: convertTitle.trim(),
                    projectId: convertProjectId || null,
                    priority: convertPriority,
                  });
                  setConvertModalSession(null);
                }}
                className="rounded-lg btn-primary px-3.5 py-1.5 text-[12.5px] font-medium"
              >
                {t(lang, 'wild.convert_todo')}
              </button>
            </div>
          </motion.div>
        </motion.div>
      )}
      </AnimatePresence>
    </section>
  );
};
