import React, { useEffect, useMemo, useState } from 'react';
import { motion } from 'framer-motion';
import { ChevronDown, Link2, RefreshCw, Search, Send, Sparkles, X } from 'lucide-react';
import type { AgentSession, AgentType, AppStatePayload, Project, SessionState, TaskPriority, TodoTask } from '../types';
import { isSessionBoundToTask, sessionBoundTaskIds } from '../types';
import { sessionStateLabel, t } from '../i18n';
import { AgentBadge, cleanDisplayHint, EnvBadge, PROJECT_COLORS, resolveProjectColor, SessionStateBadge } from './Badges';
import { SearchableSelect } from './SearchableSelect';
import { EASE_SWIFT, SPRING_MODAL } from '../motion';

export const NewTaskModal: React.FC<{
  state: AppStatePayload;
  defaultProjectId?: string | null;
  onClose: () => void;
  onCreate: (params: {
    title: string;
    description: string;
    projectId: string | null;
    priority: TaskPriority;
  }) => void;
}> = ({ state, defaultProjectId, onClose, onCreate }) => {
  const lang = state.language;
  const [title, setTitle] = useState('');
  const [description, setDescription] = useState('');
  const [projectId, setProjectId] = useState(defaultProjectId ?? '');
  const [priority, setPriority] = useState<TaskPriority>('p2');

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.14, ease: EASE_SWIFT }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-xs p-4"
    >
      <motion.form
        initial={{ opacity: 0, scale: 0.96, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.97, y: 6 }}
        transition={SPRING_MODAL}
        onSubmit={(e) => {
          e.preventDefault();
          if (!title.trim()) return;
          onCreate({ title: title.trim(), description: description.trim(), projectId: projectId || null, priority });
          onClose();
        }}
        className="w-full max-w-[460px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-5 shadow-2xl"
      >
        <div className="flex items-center justify-between">
          <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">{t(lang, 'toolbar.new_task')}</h3>
          <button type="button" onClick={onClose} className="rounded-lg p-1 text-[var(--text-muted)] hover:text-[var(--text-primary)]">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 space-y-3">
          <input
            autoFocus
            required
            type="text"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t(lang, 'quickadd.placeholder')}
            className="h-10 w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[13.5px] font-medium text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
          />
          <textarea
            rows={3}
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            placeholder={t(lang, 'detail.description_placeholder')}
            className="w-full resize-none rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-3 text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
          />
          <div className="grid grid-cols-2 gap-2.5">
            <SearchableSelect
              size="md"
              value={projectId}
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
              onChange={setProjectId}
            />
            <select
              value={priority}
              onChange={(e) => setPriority(e.target.value as TaskPriority)}
              className="h-9 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12.5px] text-[var(--text-primary)]"
            >
              {(['p0', 'p1', 'p2', 'p3'] as TaskPriority[]).map((p) => (
                <option key={p} value={p}>
                  {t(lang, `priority.${p}`)}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="mt-5 flex justify-end gap-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-xl border border-[var(--border-subtle)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-secondary)]"
          >
            {t(lang, 'dispatch.cancel')}
          </button>
          <button
            type="submit"
            disabled={!title.trim()}
            className="rounded-xl btn-primary px-4 py-2 text-[12.5px] font-medium disabled:opacity-40"
          >
            {t(lang, 'quickadd.create')}
          </button>
        </div>
      </motion.form>
    </motion.div>
  );
};

export const ProjectModal: React.FC<{
  state: AppStatePayload;
  editing?: Project | null;
  onClose: () => void;
  onSubmit: (params: { name: string; colorOrIcon: string; defaultTargetId: string | null }) => void;
}> = ({ state, editing, onClose, onSubmit }) => {
  const lang = state.language;
  const [name, setName] = useState(editing?.name ?? '');
  const [color, setColor] = useState(resolveProjectColor(editing?.color_or_icon));
  const [defaultTargetId, setDefaultTargetId] = useState(editing?.default_target_id ?? '');

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.14, ease: EASE_SWIFT }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-xs p-4"
    >
      <motion.form
        initial={{ opacity: 0, scale: 0.96, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.97, y: 6 }}
        transition={SPRING_MODAL}
        onSubmit={(e) => {
          e.preventDefault();
          if (!name.trim()) return;
          onSubmit({ name: name.trim(), colorOrIcon: color, defaultTargetId: defaultTargetId || null });
          onClose();
        }}
        className="w-full max-w-[400px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-5 shadow-2xl"
      >
        <div className="flex items-center justify-between">
          <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
            {editing ? t(lang, 'project.edit_title') : t(lang, 'project.create_title')}
          </h3>
          <button type="button" onClick={onClose} className="rounded-lg p-1 text-[var(--text-muted)] hover:text-[var(--text-primary)]">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 space-y-3.5">
          <div>
            <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
              {t(lang, 'project.name')}
            </label>
            <input
              autoFocus
              required
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t(lang, 'project.name_placeholder')}
              className="h-9 w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[13px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
            />
          </div>

          <div>
            <label className="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
              {t(lang, 'project.color')}
            </label>
            <div className="flex items-center gap-2">
              {PROJECT_COLORS.map((c) => (
                <button
                  key={c}
                  type="button"
                  onClick={() => setColor(c)}
                  className={`h-6 w-6 rounded-full transition ${
                    color === c ? 'scale-110 ring-2 ring-[var(--text-primary)] ring-offset-2 ring-offset-[var(--bg-surface)]' : ''
                  }`}
                  style={{ backgroundColor: c }}
                />
              ))}
            </div>
          </div>

          {editing && (
            <div>
              <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                {t(lang, 'project.default_target')}
              </label>
              <SearchableSelect
                size="md"
                value={defaultTargetId}
                placeholder={t(lang, 'project.none')}
                searchPlaceholder={t(lang, 'select.search_target')}
                emptyText={t(lang, 'select.no_matches')}
                options={[
                  { value: '', label: t(lang, 'project.none') },
                  ...state.targets
                    .filter((tg) => tg.project_id === editing.id)
                    .map((tg) => ({
                      value: tg.id,
                      label: tg.label,
                      badge: tg.agent_type,
                      sublabel: tg.workspace_path || (tg.ssh_host ?? undefined),
                    })),
                ]}
                onChange={setDefaultTargetId}
              />
            </div>
          )}
        </div>

        <div className="mt-5 flex justify-end gap-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-xl border border-[var(--border-subtle)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--text-secondary)]"
          >
            {t(lang, 'dispatch.cancel')}
          </button>
          <button
            type="submit"
            disabled={!name.trim()}
            className="rounded-xl btn-primary px-4 py-1.5 text-[12.5px] font-medium"
          >
            {editing ? t(lang, 'project.save') : t(lang, 'project.create')}
          </button>
        </div>
      </motion.form>
    </motion.div>
  );
};

export const DispatchModal: React.FC<{
  state: AppStatePayload;
  task: TodoTask;
  onClose: () => void;
  onDispatch: (params: { taskId: string; targetId: string | null; label: string | null; prompt: string | null }) => void;
}> = ({ state, task, onClose, onDispatch }) => {
  const lang = state.language;
  const projectTargets = task.project_id
    ? state.targets.filter((tg) => tg.project_id === task.project_id)
    : state.targets;
  const availableTargets = projectTargets.length > 0 ? projectTargets : state.targets;
  const proj = state.projects.find((p) => p.id === task.project_id);
  const initialTarget = proj?.default_target_id ?? availableTargets[0]?.id ?? '';

  const draftKey = `tether.dispatchDraft.${task.id}`;
  const loadDraft = (): { targetId?: string; label?: string; prompt?: string } => {
    try {
      const raw = window.sessionStorage.getItem(draftKey);
      return raw ? (JSON.parse(raw) as { targetId?: string; label?: string; prompt?: string }) : {};
    } catch {
      return {};
    }
  };
  const initialDraft = loadDraft();

  const [targetId, setTargetId] = useState(
    initialDraft.targetId && availableTargets.some((tg) => tg.id === initialDraft.targetId)
      ? initialDraft.targetId
      : initialTarget
  );
  const [label, setLabel] = useState(initialDraft.label ?? '');
  const [prompt, setPrompt] = useState(initialDraft.prompt ?? '');

  useEffect(() => {
    try {
      window.sessionStorage.setItem(draftKey, JSON.stringify({ targetId, label, prompt }));
    } catch {
      // ignore storage errors
    }
  }, [draftKey, targetId, label, prompt]);

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.14, ease: EASE_SWIFT }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-xs p-4"
    >
      <motion.form
        initial={{ opacity: 0, scale: 0.96, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.97, y: 6 }}
        transition={SPRING_MODAL}
        onSubmit={(e) => {
          e.preventDefault();
          try {
            window.sessionStorage.removeItem(draftKey);
          } catch {
            // ignore
          }
          onDispatch({
            taskId: task.id,
            targetId: targetId || null,
            label: label.trim() || null,
            prompt: prompt.trim() || null,
          });
          onClose();
        }}
        className="w-full max-w-[460px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-5 shadow-2xl"
      >
        <div className="flex items-center justify-between">
          <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">{t(lang, 'dispatch.title')}</h3>
          <button type="button" onClick={onClose} className="rounded-lg p-1 text-[var(--text-muted)] hover:text-[var(--text-primary)]">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-4 space-y-3">
          <div>
            <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
              {t(lang, 'dispatch.target')}
            </label>
            {availableTargets.length === 0 ? (
              <div className="rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-[12px] text-amber-600 dark:text-amber-300">
                {t(lang, 'dispatch.no_targets')}
              </div>
            ) : (
              <SearchableSelect
                size="md"
                value={targetId}
                placeholder={t(lang, 'dispatch.target')}
                searchPlaceholder={t(lang, 'select.search_target')}
                emptyText={t(lang, 'select.no_matches')}
                options={availableTargets.map((tg) => ({
                  value: tg.id,
                  label: tg.label,
                  badge:
                    tg.environment_mode === 'client_ssh'
                      ? `${tg.agent_type} · ${tg.ssh_host || 'SSH'}`
                      : `${tg.agent_type} · Local`,
                  sublabel: tg.workspace_path || undefined,
                  keywords: `${tg.agent_type} ${tg.ssh_host ?? ''} ${tg.workspace_path}`,
                }))}
                onChange={setTargetId}
              />
            )}
          </div>

          <div>
            <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
              {t(lang, 'dispatch.label')}
            </label>
            <input
              type="text"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder={t(lang, 'dispatch.label_placeholder')}
              className="h-9 w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[12.5px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
            />
          </div>

          <div>
            <label className="mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]">
              {t(lang, 'dispatch.prompt')}
            </label>
            <textarea
              rows={3}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={t(lang, 'dispatch.prompt_placeholder')}
              className="w-full resize-none rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-3 text-[12.5px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
            />
          </div>
        </div>

        <div className="mt-5 flex justify-end gap-2">
          <button
            type="button"
            onClick={onClose}
            className="rounded-xl border border-[var(--border-subtle)] px-3.5 py-2 text-[12.5px] font-medium text-[var(--text-secondary)]"
          >
            {t(lang, 'dispatch.cancel')}
          </button>
          <button
            type="submit"
            disabled={availableTargets.length === 0}
            className="inline-flex items-center gap-1.5 rounded-xl btn-primary px-4 py-2 text-[12.5px] font-medium disabled:opacity-40"
          >
            <Send className="h-3.5 w-3.5" />
            {t(lang, 'dispatch.submit')}
          </button>
        </div>
      </motion.form>
    </motion.div>
  );
};

export const BindSessionModal: React.FC<{
  state: AppStatePayload;
  task: TodoTask;
  onClose: () => void;
  onRefresh: () => void;
  onBind: (session: AgentSession, taskId: string, label?: string) => void;
}> = ({ state, task, onClose, onRefresh, onBind }) => {
  const lang = state.language;
  const [query, setQuery] = useState('');
  const [agentFilter, setAgentFilter] = useState<'all' | AgentType>('all');
  const [envFilter, setEnvFilter] = useState<'all' | 'local' | 'ssh'>('all');
  const [stateFilter, setStateFilter] = useState<'all' | SessionState>('all');
  const [sortBy, setSortBy] = useState<'match' | 'recent' | 'state' | 'title'>('match');

  const taskProject = task.project_id
    ? state.projects.find((p) => p.id === task.project_id)
    : undefined;
  const projectTargets = useMemo(
    () => (task.project_id ? state.targets.filter((tg) => tg.project_id === task.project_id) : []),
    [state.targets, task.project_id]
  );

  const isProjectMatch = (s: AgentSession): boolean => {
    if (!taskProject) return false;
    const wsLower = (s.workspace_path ?? '').toLowerCase();
    const projNameLower = taskProject.name.toLowerCase();
    if (projNameLower && wsLower.includes(projNameLower)) return true;
    return projectTargets.some((tg) => {
      const tgPath = tg.workspace_path.trim().toLowerCase();
      if (tgPath && wsLower && (wsLower === tgPath || wsLower.startsWith(`${tgPath}/`))) {
        if (tg.environment_mode === 'client_ssh' && tg.ssh_host) {
          return (s.ssh_host ?? '').toLowerCase() === tg.ssh_host.toLowerCase();
        }
        return true;
      }
      return false;
    });
  };

  const candidateSessions = useMemo(() => {
    const seen = new Set<string>();
    const out: AgentSession[] = [];
    // Include unbound wild sessions + existing bound sessions (not yet bound to this task) for N:M sharing
    for (const s of state.wild_sessions) {
      if (s.state === 'closed' || isSessionBoundToTask(s, task.id)) continue;
      const k = `${s.agent_type}:${s.external_session_id}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(s);
    }
    for (const s of state.sessions) {
      if (s.state === 'closed' || isSessionBoundToTask(s, task.id)) continue;
      const k = `${s.agent_type}:${s.external_session_id}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push(s);
    }
    return out;
  }, [state.wild_sessions, state.sessions, task.id]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const stateRank: Record<SessionState, number> = {
      waiting_input: 0,
      failed: 1,
      running: 2,
      blocked: 3,
      queued: 4,
      turn_done: 5,
      closed: 6,
    };
    const items = candidateSessions.filter((s) => {
      if (agentFilter !== 'all' && s.agent_type !== agentFilter) return false;
      const isSsh = s.environment_mode === 'client_ssh' || Boolean(s.ssh_host);
      if (envFilter === 'ssh' && !isSsh) return false;
      if (envFilter === 'local' && isSsh) return false;
      if (stateFilter !== 'all' && s.state !== stateFilter) return false;
      if (!q) return true;
      return (
        s.label.toLowerCase().includes(q) ||
        s.last_hint.toLowerCase().includes(q) ||
        s.external_session_id.toLowerCase().includes(q) ||
        (s.workspace_path ?? '').toLowerCase().includes(q) ||
        (s.ssh_host ?? '').toLowerCase().includes(q)
      );
    });
    return items.sort((a, b) => {
      switch (sortBy) {
        case 'match': {
          const am = isProjectMatch(a) ? 0 : 1;
          const bm = isProjectMatch(b) ? 0 : 1;
          if (am !== bm) return am - bm;
          return b.last_active_at.localeCompare(a.last_active_at);
        }
        case 'recent':
          return b.last_active_at.localeCompare(a.last_active_at);
        case 'state': {
          const d = (stateRank[a.state] ?? 9) - (stateRank[b.state] ?? 9);
          return d !== 0 ? d : b.last_active_at.localeCompare(a.last_active_at);
        }
        case 'title':
          return (a.label || a.external_session_id).localeCompare(b.label || b.external_session_id);
      }
    });
  }, [candidateSessions, query, agentFilter, envFilter, stateFilter, sortBy, taskProject, projectTargets]);

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.14, ease: EASE_SWIFT }}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 backdrop-blur-xs p-4"
    >
      <motion.div
        initial={{ opacity: 0, scale: 0.96, y: 8 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.97, y: 6 }}
        transition={SPRING_MODAL}
        className="flex max-h-[80vh] w-full max-w-[640px] flex-col overflow-hidden rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-surface)] shadow-2xl"
      >
        {/* Header */}
        <div className="flex items-center justify-between gap-3 border-b border-[var(--border-subtle)] px-5 py-3.5">
          <div className="min-w-0">
            <h3 className="text-[15px] font-semibold text-[var(--text-primary)]">
              {t(lang, 'bind_session.title')}
            </h3>
            <p className="mt-0.5 truncate text-[12px] text-[var(--text-muted)]">
              {task.title}
              {taskProject ? ` · ${taskProject.name}` : ''}
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Search & Filters */}
        <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-5 py-2.5">
          <div className="relative flex min-w-[200px] flex-1 items-center">
            <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
            <input
              autoFocus
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t(lang, 'bind_session.search_placeholder')}
              className="h-8 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-8 pr-7 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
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
            {(['all', 'antigravity', 'codex'] as const).map((a) => (
              <button
                key={a}
                type="button"
                onClick={() => setAgentFilter(a)}
                className={`rounded-md px-2 py-1 transition ${
                  agentFilter === a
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
                onClick={() => setEnvFilter(env)}
                className={`rounded-md px-2 py-1 transition ${
                  envFilter === env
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
              value={stateFilter}
              onChange={(e) => setStateFilter(e.target.value as 'all' | SessionState)}
              className="h-8 appearance-none rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-2.5 pr-6 text-[11px] font-medium text-[var(--text-secondary)] focus:border-[var(--accent-border)] focus:outline-none"
            >
              <option value="all">{t(lang, 'wild.state.all')}</option>
              {(['waiting_input', 'running', 'blocked', 'turn_done', 'failed'] as SessionState[]).map((st) => (
                <option key={st} value={st}>
                  {sessionStateLabel(lang, st)}
                </option>
              ))}
            </select>
            <ChevronDown className="pointer-events-none absolute right-1.5 top-1/2 h-3 w-3 -translate-y-1/2 text-[var(--text-muted)]" />
          </div>

          <div className="relative shrink-0">
            <select
              value={sortBy}
              onChange={(e) => setSortBy(e.target.value as 'match' | 'recent' | 'state' | 'title')}
              className="h-8 appearance-none rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-2.5 pr-6 text-[11px] font-medium text-[var(--text-secondary)] focus:border-[var(--accent-border)] focus:outline-none"
            >
              <option value="match">{t(lang, 'bind_session.sort.match')}</option>
              <option value="recent">{t(lang, 'wild.sort.recent')}</option>
              <option value="state">{t(lang, 'wild.sort.state')}</option>
              <option value="title">{t(lang, 'wild.sort.title')}</option>
            </select>
            <ChevronDown className="pointer-events-none absolute right-1.5 top-1/2 h-3 w-3 -translate-y-1/2 text-[var(--text-muted)]" />
          </div>

          <button
            type="button"
            disabled={state.is_refreshing_wild_sessions}
            onClick={onRefresh}
            title={t(lang, 'wild.refresh')}
            className="inline-flex h-8 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] disabled:opacity-50"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${state.is_refreshing_wild_sessions ? 'animate-spin' : ''}`} />
          </button>
        </div>

        {/* Matching Sessions List */}
        <div className="flex-1 overflow-y-auto p-3 space-y-1.5">
          {filtered.length === 0 ? (
            <div className="py-10 text-center text-[12.5px] text-[var(--text-muted)]">
              {t(lang, 'bind_session.empty')}
            </div>
          ) : (
            filtered.slice(0, 60).map((sess) => {
              const matched = isProjectMatch(sess);
              const existingBoundCount = sessionBoundTaskIds(sess).length;
              return (
                <div
                  key={sess.id}
                  className="flex items-center justify-between gap-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/70 px-3 py-2.5 transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface)]"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <AgentBadge agent={sess.agent_type} />
                      <EnvBadge mode={sess.environment_mode} sshHost={sess.ssh_host} />
                      <SessionStateBadge lang={lang} state={sess.state} />
                      {existingBoundCount > 0 && (
                        <span className="inline-flex items-center rounded bg-blue-500/12 px-1.5 py-[1px] text-[10px] font-medium text-blue-700 dark:text-blue-300">
                          {t(lang, 'bind_session.already_bound_other', { count: existingBoundCount })}
                        </span>
                      )}
                      {matched && (
                        <span className="inline-flex items-center gap-0.5 rounded bg-emerald-500/12 px-1.5 py-[1px] text-[10px] font-medium text-emerald-700 dark:text-emerald-300">
                          <Sparkles className="h-2.5 w-2.5" />
                          {t(lang, 'bind_session.project_match')}
                        </span>
                      )}
                    </div>
                    <div className="mt-1 truncate text-[13px] font-semibold text-[var(--text-primary)]">
                      {sess.label || sess.external_session_id}
                    </div>
                    {cleanDisplayHint(sess.last_hint) && (
                      <p className="mt-0.5 truncate text-[11.5px] text-[var(--text-muted)]">
                        {cleanDisplayHint(sess.last_hint)}
                      </p>
                    )}
                    <div className="mt-0.5 truncate font-mono text-[10.5px] text-[var(--text-muted)]/85">
                      {sess.workspace_path || sess.external_session_id}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      onBind(sess, task.id, sess.label || undefined);
                      onClose();
                    }}
                    className="btn-primary inline-flex shrink-0 items-center gap-1 rounded-lg px-3 py-1.5 text-[12px] font-medium"
                  >
                    <Link2 className="h-3.5 w-3.5" />
                    {t(lang, 'bind_session.link_btn')}
                  </button>
                </div>
              );
            })
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between border-t border-[var(--border-subtle)] px-5 py-2.5 text-[11.5px] text-[var(--text-muted)]">
          <span className="tabular-nums">
            {t(lang, 'wild.showing_of', {
              shown: Math.min(filtered.length, 60),
              total: filtered.length,
            })}
          </span>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg border border-[var(--border-subtle)] px-3 py-1 text-[12px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
          >
            {t(lang, 'dispatch.cancel')}
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
};
