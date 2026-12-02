import React, { useEffect, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import {
  Archive,
  ArrowUpLeft,
  Check,
  CheckCircle2,
  Copy,
  CornerDownRight,
  ExternalLink,
  Eye,
  EyeOff,
  Flag,
  Link2,
  ListChecks,
  Plus,
  RotateCcw,
  Send,
  SlidersHorizontal,
  Trash2,
  Unlink,
  X,
} from 'lucide-react';
import type { AgentSession, AppStatePayload, TaskPriority, TodoTask } from '../types';
import {
  isSessionBoundToTask,
  isSessionIgnoredForTask,
  sessionBoundTaskIds,
  sessionHasIndependentOverride,
  sessionHintForTask,
  sessionStateForTask,
} from '../types';
import { statusLabel, t } from '../i18n';
import {
  AgentBadge,
  cleanDisplayHint,
  EmptyIconCircle,
  EnvBadge,
  PriorityBadge,
  resolveProjectColor,
  SessionStateBadge,
  StatusBadge,
  StatusDot,
} from './Badges';
import { SearchableSelect } from './SearchableSelect';
import { isImeComposingEvent } from '../utils/ime';
import { EASE_SWIFT, SPRING_CHECK, SPRING_PILL } from '../motion';

interface TaskDetailProps {
  state: AppStatePayload;
  task: TodoTask | null;
  overlay?: boolean;
  onClose?: () => void;
  onUpdateTask: (task: TodoTask) => void;
  onDeleteTask: (taskId: string) => void;
  onMarkDone: (taskId: string) => void;
  onReopen: (taskId: string) => void;
  onArchive: (taskId: string) => void;
  onAddChecklist: (taskId: string, text: string) => void;
  onToggleChecklist: (taskId: string, itemId: string) => void;
  onDeleteChecklist: (taskId: string, itemId: string) => void;
  onAddTag: (taskId: string, tag: string) => void;
  onRemoveTag: (taskId: string, tag: string) => void;
  onAddURL: (taskId: string, url: string) => void;
  onRemoveURL: (taskId: string, url: string) => void;
  onSetAutoOpen: (taskId: string, autoOpen: boolean) => void;
  onOpenDispatch: (task: TodoTask) => void;
  onOpenBindSession: (task: TodoTask) => void;
  onBindWildSession: (session: AgentSession, taskId: string) => void;
  onFocusSession: (sessionId: string) => void;
  onToggleIgnore: (sessionId: string, ignored: boolean, taskId: string) => void;
  onUnbindSession: (sessionId: string, taskId: string) => void;
  onRenameSession: (sessionId: string, label: string) => void;
  onOpenURL: (url: string) => void;
  onSelectTask: (taskId: string) => void;
  onSetTaskParent: (taskId: string, parentTaskId: string | null) => void;
  onCreateSubtask: (parentTask: TodoTask, title: string) => void;
}

export const TaskDetail: React.FC<TaskDetailProps> = ({
  state,
  task,
  overlay = false,
  onClose,
  onUpdateTask,
  onDeleteTask,
  onMarkDone,
  onReopen,
  onArchive,
  onAddChecklist,
  onToggleChecklist,
  onDeleteChecklist,
  onAddTag,
  onRemoveTag,
  onAddURL,
  onRemoveURL,
  onSetAutoOpen,
  onOpenDispatch,
  onOpenBindSession,
  onBindWildSession,
  onFocusSession,
  onToggleIgnore,
  onUnbindSession,
  onRenameSession,
  onOpenURL,
  onSelectTask,
  onSetTaskParent,
  onCreateSubtask,
}) => {
  const lang = state.language;
  const [titleDraft, setTitleDraft] = useState('');
  const [descDraft, setDescDraft] = useState('');
  const [milestonesDraft, setMilestonesDraft] = useState('');
  const [copiedMilestones, setCopiedMilestones] = useState(false);
  const milestonesFocusedRef = useRef(false);
  const lastMilestonesTaskIdRef = useRef<string | null>(null);
  const [newSubtaskTitle, setNewSubtaskTitle] = useState('');
  const [newTag, setNewTag] = useState('');
  const [newCheck, setNewCheck] = useState('');
  const [newUrl, setNewUrl] = useState('');
  const [editingSessionId, setEditingSessionId] = useState<string | null>(null);
  const [sessionLabelDraft, setSessionLabelDraft] = useState('');

  useEffect(() => {
    setTitleDraft(task?.title ?? '');
    setDescDraft(task?.description ?? '');
    setEditingSessionId(null);
  }, [task?.id, task?.title, task?.description]);

  useEffect(() => {
    const taskChanged = lastMilestonesTaskIdRef.current !== (task?.id ?? null);
    if (taskChanged) {
      lastMilestonesTaskIdRef.current = task?.id ?? null;
      milestonesFocusedRef.current = false;
      setCopiedMilestones(false);
      setMilestonesDraft(task?.milestones ?? '');
    } else if (!milestonesFocusedRef.current) {
      setMilestonesDraft(task?.milestones ?? '');
    }
  }, [task?.id, task?.milestones]);

  if (!task) {
    return (
      <aside
        style={{ width: 'var(--detail-w, 400px)' }}
        className="flex h-full shrink-0 flex-col items-center justify-center border-l border-[var(--border-subtle)] bg-[var(--bg-surface)] p-8 text-center"
      >
        <EmptyIconCircle icon={<SlidersHorizontal className="h-4.5 w-4.5" />} />
        <h2 className="text-[14px] font-semibold text-[var(--text-primary)]">{t(lang, 'empty.detail.title')}</h2>
        <p className="mt-1 max-w-[260px] text-[12.5px] leading-relaxed text-[var(--text-muted)]">
          {t(lang, 'empty.detail.subtitle')}
        </p>
      </aside>
    );
  }

  const boundSessions: AgentSession[] = state.sessions.filter((s) => isSessionBoundToTask(s, task.id));
  const project = task.project_id ? state.projects.find((p) => p.id === task.project_id) : undefined;
  const projectRemMapping = project
    ? state.reminders?.mappings.find((m) => m.project_id === project.id && m.enabled)
    : undefined;
  const inheritedUrls = (project?.post_actions.urls ?? []).filter((u) => !task.post_actions.urls.includes(u));
  const extractedUrls = Array.from(new Set(boundSessions.flatMap((s) => s.extracted_urls))).filter(
    (u) => !task.post_actions.urls.includes(u) && !inheritedUrls.includes(u)
  );

  const commitTitle = () => {
    const trimmed = titleDraft.trim();
    if (trimmed && trimmed !== task.title) {
      onUpdateTask({ ...task, title: trimmed });
    } else {
      setTitleDraft(task.title);
    }
  };

  const commitDesc = () => {
    if (descDraft !== task.description) {
      onUpdateTask({ ...task, description: descDraft });
    }
  };

  const commitMilestones = () => {
    const trimmed = milestonesDraft.trim();
    const current = (task.milestones ?? '').trim();
    if (trimmed !== current) {
      onUpdateTask({ ...task, milestones: trimmed });
    } else if (milestonesDraft !== (task.milestones ?? '')) {
      setMilestonesDraft(task.milestones ?? '');
    }
  };

  const formatMilestoneUpdated = (iso?: string | null): string => {
    if (!iso) return '';
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return '';
    const now = new Date();
    const pad = (n: number) => String(n).padStart(2, '0');
    const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
    const sameDay =
      d.getFullYear() === now.getFullYear() &&
      d.getMonth() === now.getMonth() &&
      d.getDate() === now.getDate();
    return sameDay ? hm : `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}`;
  };

  const handleCopyMilestones = () => {
    const text = milestonesDraft.trim();
    if (!text) return;
    if (navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(text).then(() => {
        setCopiedMilestones(true);
        window.setTimeout(() => setCopiedMilestones(false), 1600);
      });
    }
  };

  const hasMilestones = Boolean(milestonesDraft.trim());
  const milestonesRows = Math.min(8, Math.max(3, milestonesDraft.split('\n').length + (hasMilestones ? 1 : 0)));
  const milestonesUpdatedLabel = formatMilestoneUpdated(task.milestones_updated_at);

  const dueDateValue = task.due_at ? task.due_at.slice(0, 10) : '';
  const doneCount = task.checklist.filter((c) => c.done).length;
  const progressPct = task.checklist.length > 0 ? Math.round((doneCount / task.checklist.length) * 100) : 0;

  // Subtask hierarchy helpers (prevent cycles in parent/child selectors)
  const taskMap = new Map(state.tasks.map((tk) => [tk.id, tk]));
  const parentTask = task.parent_task_id ? taskMap.get(task.parent_task_id) ?? null : null;
  const directSubtasks = state.tasks.filter(
    (tk) => tk.parent_task_id === task.id && tk.status !== 'archived'
  );
  const doneSubtasksCount = directSubtasks.filter((tk) => tk.status === 'done').length;

  const isDescendant = (candidateId: string, ancestorId: string): boolean => {
    let cur = taskMap.get(candidateId)?.parent_task_id ?? null;
    let hops = 0;
    while (cur && hops < 32) {
      if (cur === ancestorId) return true;
      cur = taskMap.get(cur)?.parent_task_id ?? null;
      hops += 1;
    }
    return false;
  };

  // Eligible parent candidates (same project first, excluding self & descendants)
  const eligibleParents = state.tasks
    .filter(
      (tk) =>
        tk.id !== task.id &&
        tk.status !== 'archived' &&
        !isDescendant(tk.id, task.id)
    )
    .sort((a, b) => {
      const aSame = a.project_id === task.project_id ? 0 : 1;
      const bSame = b.project_id === task.project_id ? 0 : 1;
      if (aSame !== bSame) return aSame - bSame;
      return a.title.localeCompare(b.title);
    });

  // Eligible existing tasks that can be mounted as a subtask of this task
  const eligibleChildrenToMount = state.tasks
    .filter(
      (tk) =>
        tk.id !== task.id &&
        tk.status !== 'archived' &&
        tk.parent_task_id !== task.id &&
        !isDescendant(task.id, tk.id)
    )
    .sort((a, b) => {
      const aSame = a.project_id === task.project_id ? 0 : 1;
      const bSame = b.project_id === task.project_id ? 0 : 1;
      if (aSame !== bSame) return aSame - bSame;
      return a.title.localeCompare(b.title);
    });

  return (
    <aside
      style={{ width: overlay ? 'min(var(--detail-w, 420px), 85vw)' : 'var(--detail-w, 400px)' }}
      className={`flex h-full shrink-0 flex-col border-l border-[var(--border-subtle)] bg-[var(--bg-surface)] ${
        overlay ? 'shadow-2xl' : ''
      }`}
    >
      {/* Top Action Header — flush 42px alignment with workspace search sub-bar */}
      <div className="flex h-[42px] shrink-0 items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4">
        <StatusBadge lang={lang} status={task.status} />
        <div className="flex items-center gap-1.5">
          {task.status === 'done' || task.status === 'archived' ? (
            <button
              type="button"
              onClick={() => onReopen(task.id)}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)]"
            >
              <RotateCcw className="h-3.5 w-3.5" />
              {t(lang, 'detail.reopen')}
            </button>
          ) : (
            <button
              type="button"
              onClick={() => onMarkDone(task.id)}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/[0.08] px-2.5 text-[12px] font-medium text-emerald-700 transition hover:bg-emerald-500/[0.15] dark:text-emerald-300"
            >
              <CheckCircle2 className="h-3.5 w-3.5" />
              {t(lang, 'detail.mark_done')}
            </button>
          )}
          {task.status !== 'archived' && (
            <button
              type="button"
              onClick={() => onArchive(task.id)}
              title={t(lang, 'detail.archive')}
              className="flex h-7 w-7 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
            >
              <Archive className="h-3.5 w-3.5" />
            </button>
          )}
          <button
            type="button"
            onClick={() => onDeleteTask(task.id)}
            title={t(lang, 'detail.delete')}
            className="flex h-7 w-7 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] transition hover:border-rose-500/40 hover:text-rose-500"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
          {onClose && (
            <button
              type="button"
              onClick={onClose}
              title="Close (Esc)"
              className="ml-0.5 flex h-7 w-7 items-center justify-center rounded-md text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
            >
              <X className="h-4 w-4" />
            </button>
          )}
        </div>
      </div>

      {/* Scrollable Inspector Body with smooth cross-fade on task switch */}
      <AnimatePresence mode="wait">
        <motion.div
          key={task.id}
          initial={{ opacity: 0, y: 5 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -4 }}
          transition={{ duration: 0.16, ease: EASE_SWIFT }}
          className="flex-1 overflow-y-auto p-4 space-y-5"
        >
        {/* Editable Title (auto-wrapping multi-line so long titles never clip) */}
        <div>
          <textarea
            rows={2}
            value={titleDraft}
            onChange={(e) => setTitleDraft(e.target.value)}
            onBlur={commitTitle}
            onKeyDown={(e) => {
              if (isImeComposingEvent(e)) return;
              if (e.key === 'Enter' && !e.shiftKey) {
                e.preventDefault();
                e.currentTarget.blur();
              }
            }}
            className="w-full resize-none bg-transparent text-[15px] font-semibold leading-snug tracking-tight text-[var(--text-primary)] focus:outline-none"
          />
          <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
            {parentTask && (
              <button
                type="button"
                onClick={() => onSelectTask(parentTask.id)}
                title={t(lang, 'detail.parent_task')}
                className="inline-flex max-w-full items-center gap-1 rounded-md border border-[var(--accent-border)] bg-[var(--accent-soft)] px-2 py-0.5 text-[11px] font-medium text-[var(--accent-fg)] transition hover:opacity-85"
              >
                <CornerDownRight className="h-3 w-3 shrink-0" />
                <span className="truncate">{parentTask.title}</span>
              </button>
            )}
            {projectRemMapping && (
              <div className="inline-flex items-center gap-1.5 rounded-md border border-emerald-500/20 bg-emerald-500/[0.06] px-2 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-400">
                <ListChecks className="h-3 w-3" />
                <span>
                  {t(lang, 'toolbar.reminders_linked')} · {projectRemMapping.reminder_list_name}
                </span>
              </div>
            )}
          </div>
        </div>

        {/* Metadata Strip */}
        <div className="grid grid-cols-2 gap-2.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3">
          <div>
            <label className="mb-1 block text-[10.5px] font-medium uppercase tracking-wider text-[var(--text-muted)]">
              {t(lang, 'detail.project')}
            </label>
            <SearchableSelect
              value={task.project_id ?? ''}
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
              onChange={(val) => onUpdateTask({ ...task, project_id: val || null })}
              className="h-7 rounded-md"
            />
          </div>

          <div>
            <label className="mb-1 block text-[10.5px] font-medium uppercase tracking-wider text-[var(--text-muted)]">
              {t(lang, 'detail.due_date')}
            </label>
            <div className="flex items-center gap-1">
              <input
                type="date"
                value={dueDateValue}
                onChange={(e) => {
                  const val = e.target.value;
                  onUpdateTask({ ...task, due_at: val ? `${val}T12:00:00.000Z` : null });
                }}
                className="h-7 min-w-0 flex-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 text-[11.5px] text-[var(--text-primary)] focus:border-[var(--border-strong)] focus:outline-none"
              />
              {task.due_at && (
                <button
                  type="button"
                  onClick={() => onUpdateTask({ ...task, due_at: null })}
                  title={t(lang, 'detail.clear')}
                  className="rounded p-1 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                >
                  <X className="h-3 w-3" />
                </button>
              )}
            </div>
          </div>

          <div className="col-span-2">
            <label className="mb-1 block text-[10.5px] font-medium uppercase tracking-wider text-[var(--text-muted)]">
              {t(lang, 'detail.parent_task')}
            </label>
            <SearchableSelect
              value={task.parent_task_id ?? ''}
              placeholder={t(lang, 'detail.no_parent')}
              searchPlaceholder={t(lang, 'detail.search_parent')}
              emptyText={t(lang, 'select.no_matches')}
              allowClear
              clearLabel={t(lang, 'detail.unmount_subtask')}
              options={[
                { value: '', label: t(lang, 'detail.no_parent') },
                ...eligibleParents.map((pt) => {
                  const pProj = pt.project_id
                    ? state.projects.find((p) => p.id === pt.project_id)
                    : undefined;
                  return {
                    value: pt.id,
                    label: pt.title,
                    sublabel: pProj ? `${pProj.name} · ${statusLabel(lang, pt.status)}` : statusLabel(lang, pt.status),
                    dotColor: pProj ? resolveProjectColor(pProj.color_or_icon) : undefined,
                  };
                }),
              ]}
              onChange={(val) => onSetTaskParent(task.id, val || null)}
              className="h-7 rounded-md"
            />
          </div>

          <div className="col-span-2">
            <label className="mb-1 block text-[10.5px] font-medium uppercase tracking-wider text-[var(--text-muted)]">
              {t(lang, 'detail.priority')}
            </label>
            <div className="grid grid-cols-4 gap-1">
              {(['p0', 'p1', 'p2', 'p3'] as TaskPriority[]).map((p) => {
                const active = task.priority === p;
                return (
                  <button
                    key={p}
                    type="button"
                    onClick={() => onUpdateTask({ ...task, priority: p })}
                    className={`relative rounded-md border py-1 font-mono text-[11px] font-semibold uppercase transition ${
                      active
                        ? 'border-transparent text-[var(--text-primary)]'
                        : 'border-[var(--border-subtle)] bg-transparent text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                    }`}
                  >
                    {active && (
                      <motion.span
                        layoutId={`priority-pill-${task.id}`}
                        transition={SPRING_PILL}
                        className="absolute inset-0 rounded-md border border-[var(--border-strong)] bg-[var(--bg-active)]"
                      />
                    )}
                    <span className="relative z-10">{p}</span>
                  </button>
                );
              })}
            </div>
          </div>
        </div>

        {/* Milestones / Progress Summary (Agent-writable & human-editable) */}
        <div>
          <div className="mb-1.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <Flag
                className={`h-3 w-3 ${
                  hasMilestones
                    ? 'text-emerald-600 dark:text-emerald-400'
                    : 'text-[var(--text-muted)]'
                }`}
              />
              <h3 className="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                {t(lang, 'detail.milestones')}
              </h3>
            </div>
            <div className="flex items-center gap-2">
              {hasMilestones && milestonesUpdatedLabel && (
                <span className="font-mono text-[10.5px] tabular-nums text-[var(--text-muted)]">
                  {milestonesUpdatedLabel}
                </span>
              )}
              {hasMilestones && (
                <button
                  type="button"
                  onClick={handleCopyMilestones}
                  className="inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[10.5px] font-medium text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                >
                  {copiedMilestones ? (
                    <>
                      <Check className="h-3 w-3 text-emerald-500" />
                      <span className="text-emerald-600 dark:text-emerald-400">
                        {t(lang, 'detail.milestones_copied')}
                      </span>
                    </>
                  ) : (
                    <>
                      <Copy className="h-3 w-3" />
                      <span>{t(lang, 'detail.milestones_copy')}</span>
                    </>
                  )}
                </button>
              )}
            </div>
          </div>
          <textarea
            value={milestonesDraft}
            onChange={(e) => setMilestonesDraft(e.target.value)}
            onFocus={() => {
              milestonesFocusedRef.current = true;
            }}
            onBlur={() => {
              milestonesFocusedRef.current = false;
              commitMilestones();
            }}
            onKeyDown={(e) => {
              if (isImeComposingEvent(e)) return;
              if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                e.preventDefault();
                e.currentTarget.blur();
              }
            }}
            rows={milestonesRows}
            placeholder={t(lang, 'detail.milestones_placeholder')}
            className={`w-full resize-y rounded-xl border p-3 text-[12.5px] leading-relaxed text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none transition-colors ${
              hasMilestones
                ? 'border-emerald-500/25 bg-emerald-500/[0.04] focus:border-emerald-500/50 dark:bg-emerald-500/[0.06]'
                : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] focus:border-[var(--border-strong)]'
            }`}
          />
        </div>

        {/* Subtasks Panel (macOS Reminders-style first-class child tasks) */}
        <div className="space-y-2">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-1.5">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                {t(lang, 'detail.subtasks')}
              </h3>
              {directSubtasks.length > 0 && (
                <span className="font-mono text-[11px] font-medium tabular-nums text-[var(--text-muted)]">
                  {doneSubtasksCount}/{directSubtasks.length}
                </span>
              )}
            </div>
          </div>

          {directSubtasks.length > 0 ? (
            <div className="space-y-1">
              {directSubtasks.map((sub) => {
                const subDone = sub.status === 'done';
                return (
                  <div
                    key={sub.id}
                    className="group flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/70 px-2.5 py-1.5 transition hover:border-[var(--border-strong)]"
                  >
                    <div className="flex min-w-0 flex-1 items-center gap-2">
                      <button
                        type="button"
                        onClick={() => (subDone ? onReopen(sub.id) : onMarkDone(sub.id))}
                        className={`flex h-4 w-4 shrink-0 items-center justify-center rounded border transition ${
                          subDone
                            ? 'border-emerald-500 bg-emerald-500 text-white'
                            : 'border-[var(--border-strong)] bg-[var(--bg-surface)] hover:border-emerald-500'
                        }`}
                      >
                        {subDone && <Check className="h-2.5 w-2.5" />}
                      </button>
                      <StatusDot status={sub.status} pulse={sub.status === 'in_progress'} />
                      <button
                        type="button"
                        onClick={() => onSelectTask(sub.id)}
                        className={`min-w-0 flex-1 truncate text-left text-[12.5px] font-medium transition hover:text-[var(--accent-fg)] ${
                          subDone
                            ? 'line-through text-[var(--text-muted)]'
                            : 'text-[var(--text-primary)]'
                        }`}
                      >
                        {sub.title}
                      </button>
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <PriorityBadge lang={lang} priority={sub.priority} />
                      <button
                        type="button"
                        onClick={() => onSetTaskParent(sub.id, null)}
                        title={t(lang, 'detail.unmount_subtask')}
                        className="rounded p-1 text-[var(--text-muted)] opacity-0 transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)] group-hover:opacity-100"
                      >
                        <ArrowUpLeft className="h-3 w-3" />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          ) : (
            <p className="text-[11.5px] text-[var(--text-muted)]">
              {t(lang, 'detail.subtasks_empty')}
            </p>
          )}

          {/* Inline create new subtask + mount existing task */}
          <div className="flex items-center gap-1.5">
            <input
              type="text"
              value={newSubtaskTitle}
              onChange={(e) => setNewSubtaskTitle(e.target.value)}
              onKeyDown={(e) => {
                if (isImeComposingEvent(e)) return;
                if (e.key === 'Enter' && newSubtaskTitle.trim()) {
                  e.preventDefault();
                  onCreateSubtask(task, newSubtaskTitle.trim());
                  setNewSubtaskTitle('');
                }
              }}
              placeholder={t(lang, 'detail.add_subtask_placeholder')}
              className="h-7.5 min-w-0 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:bg-[var(--bg-surface)] focus:outline-none"
            />
            <button
              type="button"
              disabled={!newSubtaskTitle.trim()}
              onClick={() => {
                if (!newSubtaskTitle.trim()) return;
                onCreateSubtask(task, newSubtaskTitle.trim());
                setNewSubtaskTitle('');
              }}
              className="flex h-7.5 w-7.5 shrink-0 items-center justify-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)] transition hover:border-[var(--accent-border)] hover:text-[var(--accent-fg)] disabled:opacity-40"
            >
              <Plus className="h-3.5 w-3.5" />
            </button>
          </div>

          {eligibleChildrenToMount.length > 0 && (
            <SearchableSelect
              value=""
              placeholder={t(lang, 'detail.mount_existing_subtask')}
              searchPlaceholder={t(lang, 'detail.search_parent')}
              emptyText={t(lang, 'select.no_matches')}
              options={eligibleChildrenToMount.map((tk) => {
                const pProj = tk.project_id
                  ? state.projects.find((p) => p.id === tk.project_id)
                  : undefined;
                return {
                  value: tk.id,
                  label: tk.title,
                  sublabel: pProj
                    ? `${pProj.name} · ${statusLabel(lang, tk.status)}`
                    : statusLabel(lang, tk.status),
                  dotColor: pProj ? resolveProjectColor(pProj.color_or_icon) : undefined,
                };
              })}
              onChange={(childId) => {
                if (childId) onSetTaskParent(childId, task.id);
              }}
              className="h-7 rounded-lg"
            />
          )}
        </div>

        {/* 1:N Agent Sessions Panel */}
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                {t(lang, 'detail.sessions')}
              </h3>
              <span className="font-mono text-[11px] font-medium tabular-nums text-[var(--text-muted)]">
                {boundSessions.length}
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => onOpenBindSession(task)}
                title={t(lang, 'bind_session.open_window_tip')}
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 py-1 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--accent-border)] hover:text-[var(--accent-fg)]"
              >
                <Link2 className="h-3 w-3" />
                {t(lang, 'bind_session.open_modal')}
              </button>
              <button
                type="button"
                onClick={() => onOpenDispatch(task)}
                className="btn-primary inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11.5px] font-medium"
              >
                <Send className="h-3 w-3" />
                {t(lang, 'detail.dispatch_session')}
              </button>
            </div>
          </div>

          {/* Direct inline searchable conversation linker (or click button above for full search modal) */}
          {state.wild_sessions.length > 0 && (
            <SearchableSelect
              value=""
              placeholder={t(lang, 'bind_session.quick_inline')}
              searchPlaceholder={t(lang, 'bind_session.search_placeholder')}
              emptyText={t(lang, 'bind_session.empty')}
              options={state.wild_sessions.slice(0, 120).map((ws) => {
                const isSsh = ws.environment_mode === 'client_ssh' || Boolean(ws.ssh_host);
                const envLabel = isSsh ? ws.ssh_host || 'SSH' : 'Local';
                const projMatch =
                  project &&
                  ((ws.workspace_path ?? '').toLowerCase().includes(project.name.toLowerCase()));
                return {
                  value: ws.id,
                  label: ws.label || ws.external_session_id,
                  sublabel: `${ws.agent_type === 'antigravity' ? 'AGY' : 'Codex'} · ${envLabel}${
                    ws.workspace_path ? ` · ${ws.workspace_path}` : ''
                  }`,
                  recommended: Boolean(projMatch),
                  badge: projMatch ? t(lang, 'bind_session.project_match') : undefined,
                  keywords: `${ws.label} ${ws.last_hint} ${ws.workspace_path ?? ''} ${ws.ssh_host ?? ''} ${ws.external_session_id}`,
                };
              })}
              onChange={(wsId) => {
                const chosen = state.wild_sessions.find((s) => s.id === wsId);
                if (chosen) onBindWildSession(chosen, task.id);
              }}
              className="h-7 rounded-lg"
            />
          )}

          {boundSessions.length === 0 ? (
            <div className="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)]/50 p-3.5 text-[12px] leading-relaxed text-[var(--text-muted)]">
              {t(lang, 'detail.no_sessions')}
            </div>
          ) : (
            <div className="space-y-2">
              {boundSessions.map((session) => {
                const effState = sessionStateForTask(session, task.id);
                const effHint = sessionHintForTask(session, task.id);
                const effIgnored = isSessionIgnoredForTask(session, task.id);
                const sharedCount = sessionBoundTaskIds(session).length;
                const hasOverride = sessionHasIndependentOverride(session, task.id);
                return (
                <div
                  key={session.id}
                  className={`rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 transition ${
                    effIgnored ? 'opacity-50' : ''
                  }`}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                      <AgentBadge agent={session.agent_type} />
                      <EnvBadge mode={session.environment_mode} sshHost={session.ssh_host} />
                      {sharedCount > 1 && (
                        <span className="inline-flex items-center rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
                          {t(lang, 'detail.shared_session', { count: sharedCount })}
                        </span>
                      )}
                      {sharedCount > 1 && hasOverride && (
                        <span className="inline-flex items-center rounded-md border border-violet-500/30 bg-violet-500/10 px-1.5 py-0.5 text-[10px] font-medium text-violet-700 dark:text-violet-300">
                          {t(lang, 'detail.independent_state')}
                        </span>
                      )}
                    </div>
                    <SessionStateBadge lang={lang} state={effState} />
                  </div>

                  {/* Session label */}
                  <div className="mt-2 flex items-center justify-between gap-2">
                    {editingSessionId === session.id ? (
                      <input
                        autoFocus
                        type="text"
                        value={sessionLabelDraft}
                        onChange={(e) => setSessionLabelDraft(e.target.value)}
                        onBlur={() => {
                          onRenameSession(session.id, sessionLabelDraft.trim());
                          setEditingSessionId(null);
                        }}
                        onKeyDown={(e) => {
                          if (isImeComposingEvent(e)) return;
                          if (e.key === 'Enter') e.currentTarget.blur();
                          if (e.key === 'Escape') setEditingSessionId(null);
                        }}
                        placeholder={t(lang, 'detail.rename_placeholder')}
                        className="w-full rounded border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-2 py-0.5 text-[12.5px] text-[var(--text-primary)] focus:outline-none"
                      />
                    ) : (
                      <div
                        onDoubleClick={() => {
                          setEditingSessionId(session.id);
                          setSessionLabelDraft(session.label);
                        }}
                        className="truncate text-[12.5px] font-medium text-[var(--text-primary)]"
                        title={session.external_session_id}
                      >
                        {session.label || session.external_session_id}
                        {effIgnored && (
                          <span className="ml-1.5 rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                            {t(lang, 'detail.ignored_badge')}
                          </span>
                        )}
                      </div>
                    )}
                  </div>

                  {cleanDisplayHint(effHint) && (
                    <p className="mt-1 line-clamp-2 text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                      {cleanDisplayHint(effHint)}
                    </p>
                  )}

                  {session.workspace_path && (
                    <div className="mt-1.5 truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                      {session.workspace_path}
                    </div>
                  )}

                  {session.extracted_urls.length > 0 && (
                    <div className="mt-2 flex flex-wrap gap-1">
                      {session.extracted_urls.map((u) => (
                        <button
                          key={u}
                          type="button"
                          onClick={() => onOpenURL(u)}
                          className="inline-flex max-w-full items-center gap-1 truncate rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 py-0.5 text-[11px] text-[var(--text-primary)] transition hover:border-[var(--border-strong)]"
                        >
                          <ExternalLink className="h-2.5 w-2.5 shrink-0 text-[var(--text-muted)]" />
                          <span className="truncate">{u.replace(/^https?:\/\//, '')}</span>
                        </button>
                      ))}
                    </div>
                  )}

                  <div className="mt-2.5 flex items-center justify-between border-t border-[var(--border-subtle)] pt-2">
                    <button
                      type="button"
                      onClick={() => onFocusSession(session.id)}
                      title={t(lang, 'detail.focus_with_cmd_hint')}
                      className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 py-1 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)]"
                    >
                      <ExternalLink className="h-3 w-3" />
                      {t(lang, 'detail.focus')}
                    </button>
                    <div className="flex items-center gap-1">
                      <button
                        type="button"
                        onClick={() => onToggleIgnore(session.id, !effIgnored, task.id)}
                        className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                      >
                        {effIgnored ? <Eye className="h-3 w-3" /> : <EyeOff className="h-3 w-3" />}
                        {effIgnored ? t(lang, 'detail.unignore') : t(lang, 'detail.ignore')}
                      </button>
                      <button
                        type="button"
                        onClick={() => onUnbindSession(session.id, task.id)}
                        className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-[11px] font-medium text-[var(--text-secondary)] transition hover:bg-rose-500/12 hover:text-rose-500"
                      >
                        <Unlink className="h-3 w-3" />
                        {t(lang, 'detail.unbind')}
                      </button>
                    </div>
                  </div>
                </div>
                );
              })}
            </div>
          )}
        </div>

        {/* Description */}
        <div>
          <h3 className="mb-1.5 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            {t(lang, 'detail.description')}
          </h3>
          <textarea
            value={descDraft}
            onChange={(e) => setDescDraft(e.target.value)}
            onBlur={commitDesc}
            rows={4}
            placeholder={t(lang, 'detail.description_placeholder')}
            className="w-full resize-none rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 text-[12.5px] leading-relaxed text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
          />
        </div>

        {/* Checklist */}
        <div>
          <div className="mb-1.5 flex items-center justify-between">
            <h3 className="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
              {t(lang, 'detail.checklist')}
            </h3>
            {task.checklist.length > 0 && (
              <span className="font-mono text-[11px] font-medium tabular-nums text-[var(--text-muted)]">
                {doneCount}/{task.checklist.length} · {progressPct}%
              </span>
            )}
          </div>
          {task.checklist.length > 0 && (
            <div className="mb-2 h-1 overflow-hidden rounded-full bg-[var(--bg-elevated)]">
              <motion.div
                className="h-full rounded-full bg-[var(--text-primary)]"
                initial={false}
                animate={{ width: `${progressPct}%` }}
                transition={SPRING_CHECK}
              />
            </div>
          )}
          <div className="space-y-1.5">
            {task.checklist.map((item) => (
              <div
                key={item.id}
                className="group flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5"
              >
                <button
                  type="button"
                  onClick={() => onToggleChecklist(task.id, item.id)}
                  className="flex min-w-0 flex-1 items-center gap-2 text-left"
                >
                  <motion.span
                    animate={{ scale: item.done ? [0.82, 1.12, 1] : 1 }}
                    transition={SPRING_CHECK}
                    className={`flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors ${
                      item.done
                        ? 'border-[var(--text-primary)] bg-[var(--text-primary)] text-[var(--bg-canvas)]'
                        : 'border-[var(--border-strong)] bg-transparent'
                    }`}
                  >
                    {item.done && <Check className="h-3 w-3" />}
                  </motion.span>
                  <span
                    className={`truncate text-[12.5px] ${
                      item.done ? 'text-[var(--text-muted)] line-through' : 'text-[var(--text-primary)]'
                    }`}
                  >
                    {item.text}
                  </span>
                </button>
                <button
                  type="button"
                  onClick={() => onDeleteChecklist(task.id, item.id)}
                  className="opacity-0 text-[var(--text-muted)] hover:text-rose-500 group-hover:opacity-100"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}
            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (!newCheck.trim()) return;
                onAddChecklist(task.id, newCheck.trim());
                setNewCheck('');
              }}
              className="flex items-center gap-1.5"
            >
              <input
                type="text"
                value={newCheck}
                onChange={(e) => setNewCheck(e.target.value)}
                placeholder={t(lang, 'detail.add_checklist')}
                className="h-8 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
              />
              <button
                type="submit"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
              >
                <Plus className="h-3.5 w-3.5" />
              </button>
            </form>
          </div>
        </div>

        {/* Tags */}
        <div>
          <h3 className="mb-1.5 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            {t(lang, 'detail.tags')}
          </h3>
          <div className="flex flex-wrap items-center gap-1.5">
            {task.tags.map((tag) => (
              <span
                key={tag}
                className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-0.5 text-[11.5px] text-[var(--text-secondary)]"
              >
                #{tag}
                <button
                  type="button"
                  onClick={() => onRemoveTag(task.id, tag)}
                  className="text-[var(--text-muted)] hover:text-rose-500"
                >
                  <X className="h-3 w-3" />
                </button>
              </span>
            ))}
            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (!newTag.trim()) return;
                onAddTag(task.id, newTag.trim());
                setNewTag('');
              }}
              className="inline-flex"
            >
              <input
                type="text"
                value={newTag}
                onChange={(e) => setNewTag(e.target.value)}
                placeholder={t(lang, 'detail.add_tag')}
                className="h-6 w-24 rounded-md border border-dashed border-[var(--border-strong)] bg-transparent px-2 text-[11.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] transition-all focus:w-32 focus:border-[var(--text-secondary)] focus:outline-none"
              />
            </form>
          </div>
        </div>

        {/* Follow-up URLs */}
        <div>
          <div className="mb-2 flex items-center justify-between">
            <h3 className="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
              {t(lang, 'detail.follow_up_urls')}
            </h3>
            <label className="inline-flex cursor-pointer items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)]">
              <input
                type="checkbox"
                checked={task.post_actions.auto_open}
                onChange={(e) => onSetAutoOpen(task.id, e.target.checked)}
                className="accent-zinc-900 dark:accent-zinc-100"
              />
              {t(lang, 'detail.auto_open')}
            </label>
          </div>

          <div className="space-y-1.5">
            {task.post_actions.urls.map((u) => (
              <div
                key={u}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5"
              >
                <button
                  type="button"
                  onClick={() => onOpenURL(u)}
                  className="flex min-w-0 flex-1 items-center gap-1.5 truncate text-left text-[12px] text-[var(--text-primary)] hover:underline"
                >
                  <Link2 className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                  <span className="truncate">{u}</span>
                </button>
                <button
                  type="button"
                  onClick={() => onRemoveURL(task.id, u)}
                  className="text-[var(--text-muted)] hover:text-rose-500"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            ))}

            {inheritedUrls.map((u) => (
              <div
                key={`proj-${u}`}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)]/70 px-2.5 py-1.5"
              >
                <button
                  type="button"
                  onClick={() => onOpenURL(u)}
                  className="flex min-w-0 flex-1 items-center gap-1.5 truncate text-left text-[12px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                >
                  <ExternalLink className="h-3 w-3 shrink-0" />
                  <span className="truncate">{u}</span>
                </button>
                <span className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                  {t(lang, 'detail.inherited')}
                </span>
              </div>
            ))}

            {extractedUrls.map((u) => (
              <div
                key={`ext-${u}`}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5"
              >
                <button
                  type="button"
                  onClick={() => onOpenURL(u)}
                  className="flex min-w-0 flex-1 items-center gap-1.5 truncate text-left text-[12px] text-[var(--text-primary)] hover:underline"
                >
                  <ExternalLink className="h-3 w-3 shrink-0 text-emerald-500" />
                  <span className="truncate">{u}</span>
                </button>
                <span className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                  {t(lang, 'detail.extracted')}
                </span>
              </div>
            ))}

            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (!newUrl.trim()) return;
                onAddURL(task.id, newUrl.trim());
                setNewUrl('');
              }}
              className="flex items-center gap-1.5 pt-1"
            >
              <input
                type="url"
                value={newUrl}
                onChange={(e) => setNewUrl(e.target.value)}
                placeholder={t(lang, 'detail.add_url_placeholder')}
                className="h-8 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
              />
              <button
                type="submit"
                className="h-8 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[12px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
              >
                {t(lang, 'detail.add')}
              </button>
            </form>
          </div>
        </div>
        </motion.div>
      </AnimatePresence>
    </aside>
  );
};
