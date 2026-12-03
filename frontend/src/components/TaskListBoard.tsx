import React, { useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import {
  ArrowDown,
  ArrowRight,
  ArrowUp,
  ArrowUpLeft,
  ArrowUpRight,
  Calendar,
  Check,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  CornerDownRight,
  ExternalLink,
  Flag,
  FolderKanban,
  Inbox,
  Kanban,
  Layers,
  LayoutList,
  Link2,
  ListChecks,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  SlidersHorizontal,
  Sparkles,
  X,
} from 'lucide-react';
import {
  INBOX_PROJECT_KEY,
  isSessionIgnoredForTask,
  sessionBoundTaskIds,
  sessionHintForTask,
  sessionStateForTask,
  type AgentSession,
  type AppStatePayload,
  type Project,
  type ProjectScope,
  type SortDirection,
  type StatusFilter,
  type TaskPriority,
  type TaskQuickFilters,
  type TaskSortOption,
  type TaskStatus,
  type TaskViewMode,
  type TodoTask,
} from '../types';
import { statusLabel, t } from '../i18n';
import { isMacPlatform, isPrimaryModEvent } from '../utils/platform';
import {
  cleanDisplayHint,
  EmptyIconCircle,
  PriorityBadge,
  ProjectBadgeIcon,
  resolveProjectColor,
  SessionStateBadge,
  StatusDot,
} from './Badges';
import { tetherBridge } from '../bridge';
import { EASE_SWIFT, SPRING_PILL } from '../motion';

interface TaskListBoardProps {
  state: AppStatePayload;
  projectScope: ProjectScope;
  selectedStatuses: TaskStatus[];
  statusProjectFilters: string[];
  tasks: TodoTask[];
  scopeTasksUnfilteredByStatus: TodoTask[];
  selectedTaskId: string | null;
  viewMode: TaskViewMode;
  sortOption: TaskSortOption;
  sortDirection: SortDirection;
  priorityFilters: TaskPriority[];
  quickFilters: TaskQuickFilters;
  searchText: string;
  groupByProject: boolean;
  searchInputRef: React.RefObject<HTMLInputElement | null>;
  onSelectTask: (taskId: string) => void;
  onToggleStatusFilter: (status: TaskStatus) => void;
  onClearStatuses: () => void;
  onToggleStatusProjectFilter: (id: string) => void;
  onClearStatusProjectFilters: () => void;
  onEnterProject: (projectId: string) => void;
  onChangeViewMode: (mode: TaskViewMode) => void;
  onChangeSort: (sort: TaskSortOption) => void;
  onToggleSortDirection: () => void;
  onTogglePriorityFilter: (priority: TaskPriority) => void;
  onChangeQuickFilters: (next: TaskQuickFilters) => void;
  onClearAllFilters: () => void;
  onChangeSearch: (q: string) => void;
  onToggleGroupByProject: () => void;
  onEditProject: (project: Project) => void;
  onOpenRemindersSettings: () => void;
  onSyncProjectReminders: (projectId: string) => void;
  onOpenNewTask: () => void;
  onQuickMarkDone: (taskId: string) => void;
  onQuickFocus: (taskId: string) => void;
  cmdPressed: boolean;
  onResetCmdPressed: () => void;
  onCmdJumpUsed?: () => void;
  onSetTaskParent: (taskId: string, parentTaskId: string | null) => void;
  onOpenBindSession: (task: TodoTask) => void;
  detailSlot?: React.ReactNode;
}

const BOARD_DEFAULT_COLUMNS: TaskStatus[] = ['backlog', 'attention', 'in_progress', 'blocked', 'in_review'];
const BOARD_ALL_ORDER: TaskStatus[] = ['backlog', 'attention', 'in_progress', 'blocked', 'in_review', 'done', 'archived'];
const ALL_PRIORITIES: TaskPriority[] = ['p0', 'p1', 'p2', 'p3'];
const BOARD_COLLAPSED_LANES_KEY = 'tether.boardCollapsedLanes';

function readStoredCollapsedLanes(): Set<TaskStatus> {
  try {
    const raw = window.localStorage.getItem(BOARD_COLLAPSED_LANES_KEY);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      const valid = parsed.filter((item): item is TaskStatus =>
        typeof item === 'string' && (BOARD_ALL_ORDER as readonly string[]).includes(item)
      );
      return new Set(valid);
    }
  } catch {
    // ignore storage errors
  }
  return new Set();
}

const STATUS_TABS: Array<{ id: StatusFilter; labelKey: string; dotColor?: string; pulse?: boolean }> = [
  { id: 'all', labelKey: 'nav.all' },
  { id: 'backlog', labelKey: 'nav.backlog' },
  { id: 'attention', labelKey: 'nav.attention', dotColor: 'bg-amber-500' },
  { id: 'in_progress', labelKey: 'nav.in_progress', dotColor: 'bg-blue-600 dark:bg-blue-400', pulse: true },
  { id: 'blocked', labelKey: 'nav.blocked', dotColor: 'bg-violet-500 dark:bg-violet-400' },
  { id: 'in_review', labelKey: 'nav.in_review', dotColor: 'bg-emerald-500' },
  { id: 'done', labelKey: 'nav.done' },
  { id: 'archived', labelKey: 'nav.archived' },
];

export const TaskListBoard: React.FC<TaskListBoardProps> = ({
  state,
  projectScope,
  selectedStatuses,
  statusProjectFilters,
  tasks,
  scopeTasksUnfilteredByStatus,
  selectedTaskId,
  viewMode,
  sortOption,
  sortDirection,
  priorityFilters,
  quickFilters,
  searchText,
  groupByProject,
  searchInputRef,
  onSelectTask,
  onToggleStatusFilter,
  onClearStatuses,
  onToggleStatusProjectFilter,
  onClearStatusProjectFilters,
  onEnterProject,
  onChangeViewMode,
  onChangeSort,
  onToggleSortDirection,
  onTogglePriorityFilter,
  onChangeQuickFilters,
  onClearAllFilters,
  onChangeSearch,
  onToggleGroupByProject,
  onEditProject,
  onOpenRemindersSettings,
  onSyncProjectReminders,
  onOpenNewTask,
  onQuickMarkDone,
  onQuickFocus,
  cmdPressed,
  onResetCmdPressed,
  onCmdJumpUsed,
  onSetTaskParent,
  onOpenBindSession,
  detailSlot,
}) => {
  const lang = state.language;
  const boardContainerRef = useRef<HTMLDivElement | null>(null);
  const filterPopoverRef = useRef<HTMLDivElement | null>(null);
  const [filterOpen, setFilterOpen] = useState(false);
  const [boardSize, setBoardSize] = useState<{ width: number; height: number }>({
    width: 1000,
    height: 680,
  });
  const [collapsedParents, setCollapsedParents] = useState<Set<string>>(() => new Set());
  const [collapsedLanes, setCollapsedLanes] = useState<Set<TaskStatus>>(readStoredCollapsedLanes);
  const [hoveredTaskId, setHoveredTaskId] = useState<string | null>(null);
  const [draggedTaskId, setDraggedTaskId] = useState<string | null>(null);
  const [dropTargetTaskId, setDropTargetTaskId] = useState<string | null>(null);

  const toggleLaneCollapsed = (status: TaskStatus) => {
    setCollapsedLanes((prev) => {
      const next = new Set(prev);
      if (next.has(status)) next.delete(status);
      else next.add(status);
      try {
        window.localStorage.setItem(BOARD_COLLAPSED_LANES_KEY, JSON.stringify(Array.from(next)));
      } catch {
        // ignore storage errors
      }
      return next;
    });
  };

  useEffect(() => {
    if (!filterOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (filterPopoverRef.current && !filterPopoverRef.current.contains(e.target as Node)) {
        setFilterOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setFilterOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [filterOpen]);

  useEffect(() => {
    if (viewMode !== 'board') return;
    const el = boardContainerRef.current;
    if (!el) return;
    const measure = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        setBoardSize((prev) =>
          Math.abs(prev.width - rect.width) > 4 || Math.abs(prev.height - rect.height) > 4
            ? { width: rect.width, height: rect.height }
            : prev
        );
      }
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [viewMode, tasks.length]);

  const projectMap = useMemo(
    () => new Map<string, Project>(state.projects.map((p) => [p.id, p])),
    [state.projects]
  );

  const remindersMapByProject = useMemo(
    () =>
      new Map(
        (state.reminders?.mappings ?? [])
          .filter((m) => m.enabled)
          .map((m) => [m.project_id, m])
      ),
    [state.reminders?.mappings]
  );

  const sessionsByTask = useMemo(() => {
    const map = new Map<string, AgentSession[]>();
    for (const s of state.sessions) {
      const tids = sessionBoundTaskIds(s);
      for (const tid of tids) {
        const arr = map.get(tid) ?? [];
        arr.push(s);
        map.set(tid, arr);
      }
    }
    return map;
  }, [state.sessions]);

  const activeProject =
    projectScope.kind === 'project' ? projectMap.get(projectScope.projectId) ?? null : null;
  const activeProjectMapping = activeProject ? remindersMapByProject.get(activeProject.id) : undefined;
  const canGroupByProject = projectScope.kind === 'all';
  const hideCardProjectPill = projectScope.kind === 'project';

  const activeFilterCount =
    priorityFilters.length +
    (quickFilters.hasSession ? 1 : 0) +
    (quickFilters.hasSubtasks ? 1 : 0) +
    (quickFilters.hasDueDate ? 1 : 0);
  const hasAnyFilterApplied =
    activeFilterCount > 0 || statusProjectFilters.length > 0 || Boolean(searchText.trim());

  // Per-status counts scoped to the current Sidebar Project / Inbox / All Projects (and multi-selected project chips)
  const statusCounts = useMemo(() => {
    const counts: Record<StatusFilter, number> = {
      all: 0,
      attention: 0,
      in_progress: 0,
      blocked: 0,
      in_review: 0,
      backlog: 0,
      done: 0,
      archived: 0,
    };
    const projSet =
      projectScope.kind === 'all' && statusProjectFilters.length > 0
        ? new Set(statusProjectFilters)
        : null;
    for (const tk of scopeTasksUnfilteredByStatus) {
      if (projSet && !projSet.has(tk.project_id ?? INBOX_PROJECT_KEY)) continue;
      counts[tk.status] += 1;
      if (tk.status !== 'archived') {
        counts.all += 1;
      }
    }
    return counts;
  }, [scopeTasksUnfilteredByStatus, projectScope.kind, statusProjectFilters]);

  // Multi-select project filter chips inside All Projects (click toggles each project on/off)
  const projectSliceChips = useMemo(() => {
    if (projectScope.kind !== 'all') return [];
    const byKey = new Map<string, { id: string; name: string; color?: string; count: number }>();
    const statusSet = new Set(selectedStatuses);
    const statusMatched = scopeTasksUnfilteredByStatus.filter((tk) =>
      selectedStatuses.length === 0 ? tk.status !== 'archived' : statusSet.has(tk.status)
    );
    for (const tk of statusMatched) {
      const key = tk.project_id ?? INBOX_PROJECT_KEY;
      const existing = byKey.get(key);
      if (existing) {
        existing.count += 1;
      } else if (tk.project_id) {
        const p = projectMap.get(tk.project_id);
        if (p) {
          byKey.set(key, {
            id: p.id,
            name: p.name,
            color: resolveProjectColor(p.color_or_icon),
            count: 1,
          });
        }
      } else {
        byKey.set(key, { id: INBOX_PROJECT_KEY, name: t(lang, 'nav.inbox'), count: 1 });
      }
    }
    return Array.from(byKey.values()).sort((a, b) => {
      if (a.id === INBOX_PROJECT_KEY) return 1;
      if (b.id === INBOX_PROJECT_KEY) return -1;
      return b.count - a.count;
    });
  }, [projectScope.kind, scopeTasksUnfilteredByStatus, selectedStatuses, projectMap, lang]);

  // Grouped tasks by Project when List + groupByProject is ON (works in All Projects and multi-project views)
  const groupedSections = useMemo(() => {
    if (!groupByProject || !canGroupByProject) return [];
    const groups = new Map<string, { project: Project | null; tasks: TodoTask[] }>();
    for (const tk of tasks) {
      const key = tk.project_id ?? INBOX_PROJECT_KEY;
      const existing = groups.get(key);
      if (existing) {
        existing.tasks.push(tk);
      } else {
        groups.set(key, {
          project: tk.project_id ? projectMap.get(tk.project_id) ?? null : null,
          tasks: [tk],
        });
      }
    }
    return Array.from(groups.entries()).sort(([ka, ga], [kb, gb]) => {
      if (ka === INBOX_PROJECT_KEY) return 1;
      if (kb === INBOX_PROJECT_KEY) return -1;
      if ((ga.project?.pinned ?? false) !== (gb.project?.pinned ?? false)) {
        return ga.project?.pinned ? -1 : 1;
      }
      return (ga.project?.name ?? '').localeCompare(gb.project?.name ?? '');
    });
  }, [groupByProject, canGroupByProject, tasks, projectMap]);

  const allTaskById = useMemo(
    () => new Map<string, TodoTask>(state.tasks.map((tk) => [tk.id, tk])),
    [state.tasks]
  );

  // Parent -> direct children IDs across all non-archived tasks (for hover family highlight)
  const childrenIdsByParent = useMemo(() => {
    const map = new Map<string, string[]>();
    for (const tk of state.tasks) {
      if (!tk.parent_task_id || tk.status === 'archived') continue;
      const arr = map.get(tk.parent_task_id) ?? [];
      arr.push(tk.id);
      map.set(tk.parent_task_id, arr);
    }
    return map;
  }, [state.tasks]);

  // When hovering a task that has a parent or subtasks, highlight the linked parent/child family
  const hoveredFamilyIds = useMemo(() => {
    const set = new Set<string>();
    if (!hoveredTaskId) return set;
    const hovered = allTaskById.get(hoveredTaskId);
    if (!hovered) return set;

    // Ancestors
    let cursor = hovered.parent_task_id ?? null;
    let hops = 0;
    while (cursor && hops < 32) {
      if (set.has(cursor)) break;
      set.add(cursor);
      cursor = allTaskById.get(cursor)?.parent_task_id ?? null;
      hops += 1;
    }

    // Descendants
    const queue = [...(childrenIdsByParent.get(hoveredTaskId) ?? [])];
    while (queue.length > 0 && set.size < 64) {
      const cid = queue.shift()!;
      if (set.has(cid)) continue;
      set.add(cid);
      const grandChildren = childrenIdsByParent.get(cid);
      if (grandChildren) queue.push(...grandChildren);
    }

    if (set.size > 0) {
      set.add(hoveredTaskId);
    }
    return set;
  }, [hoveredTaskId, allTaskById, childrenIdsByParent]);

  // Total & completed subtask counts per parent across all non-archived tasks
  const subtaskStatsByParent = useMemo(() => {
    const map = new Map<string, { total: number; done: number }>();
    for (const tk of state.tasks) {
      if (!tk.parent_task_id || tk.status === 'archived') continue;
      const entry = map.get(tk.parent_task_id) ?? { total: 0, done: 0 };
      entry.total += 1;
      if (tk.status === 'done') entry.done += 1;
      map.set(tk.parent_task_id, entry);
    }
    return map;
  }, [state.tasks]);

  const isDescendantOf = (candidateId: string, ancestorId: string): boolean => {
    let cursor = allTaskById.get(candidateId)?.parent_task_id ?? null;
    let hops = 0;
    while (cursor && hops < 32) {
      if (cursor === ancestorId) return true;
      cursor = allTaskById.get(cursor)?.parent_task_id ?? null;
      hops += 1;
    }
    return false;
  };

  const toggleParentCollapsed = (parentId: string) => {
    setCollapsedParents((prev) => {
      const next = new Set(prev);
      if (next.has(parentId)) next.delete(parentId);
      else next.add(parentId);
      return next;
    });
  };

  const formatShortDue = (iso?: string | null): string | null => {
    if (!iso) return null;
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return null;
    const mm = String(d.getMonth() + 1).padStart(2, '0');
    const dd = String(d.getDate()).padStart(2, '0');
    return `${mm}/${dd}`;
  };

  // Render a list/column of tasks as a macOS-Reminders-style nested tree (with drag-and-drop mounting)
  const renderTaskTree = (
    subset: TodoTask[],
    compact = false,
    hideProjectPill = false
  ): React.ReactNode => {
    const subsetIds = new Set(subset.map((t) => t.id));
    const childrenMap = new Map<string, TodoTask[]>();
    const roots: TodoTask[] = [];

    for (const tk of subset) {
      if (tk.parent_task_id && subsetIds.has(tk.parent_task_id)) {
        const arr = childrenMap.get(tk.parent_task_id) ?? [];
        arr.push(tk);
        childrenMap.set(tk.parent_task_id, arr);
      } else {
        roots.push(tk);
      }
    }

    const renderNode = (task: TodoTask, depth: number): React.ReactNode => {
      const isSelected = selectedTaskId === task.id;
      const project = task.project_id ? projectMap.get(task.project_id) : undefined;
      const boundSessions = (sessionsByTask.get(task.id) ?? []).filter(
        (s) => !isSessionIgnoredForTask(s, task.id)
      );
      const doneChecks = task.checklist.filter((c) => c.done).length;
      const primarySession =
        boundSessions.find((s) => {
          const st = sessionStateForTask(s, task.id);
          return st === 'waiting_input' || st === 'failed';
        }) ??
        boundSessions.find((s) => sessionStateForTask(s, task.id) === 'running') ??
        boundSessions.find((s) => sessionStateForTask(s, task.id) === 'blocked') ??
        boundSessions[0];
      const primaryState = primarySession ? sessionStateForTask(primarySession, task.id) : undefined;
      const visibleChildren = childrenMap.get(task.id) ?? [];
      const subStats = subtaskStatsByParent.get(task.id);
      const isCollapsed = collapsedParents.has(task.id);
      const dueStr = formatShortDue(task.due_at);
      // Filter out noisy internal `#reminders` tag on cards
      const visibleTags = task.tags.filter((tg) => tg.toLowerCase() !== 'reminders');
      const cleanedSessionHint = cleanDisplayHint(
        primarySession ? sessionHintForTask(primarySession, task.id) : undefined
      );
      const urgentSessionHint =
        primarySession &&
        (primaryState === 'waiting_input' || primaryState === 'failed' || primaryState === 'blocked')
          ? cleanedSessionHint
          : '';
      const cleanedMilestones = (task.milestones ?? '').trim().replace(/\s+/g, ' ');
      const showingMilestones = !urgentSessionHint && Boolean(cleanedMilestones);
      // Prefer urgent session alert when waiting/failed/blocked; then milestone summary; otherwise task description / hint
      const notePreview = (
        urgentSessionHint ||
        cleanedMilestones ||
        task.description ||
        cleanedSessionHint ||
        ''
      ).trim();
      const parentForBreadcrumb =
        depth === 0 && task.parent_task_id ? allTaskById.get(task.parent_task_id) : undefined;
      const isDropTarget = dropTargetTaskId === task.id && draggedTaskId !== task.id;
      const hasHoveredFamily = hoveredFamilyIds.size > 0;
      const isFamilyLinked = hasHoveredFamily && hoveredFamilyIds.has(task.id);
      const isFamilyDimmed = hasHoveredFamily && !isFamilyLinked;
      const primarySessionName = primarySession
        ? (primarySession.label?.trim() || primarySession.external_session_id || '').trim()
        : '';
      const cmdJumpReady = cmdPressed && Boolean(primarySession);
      const isCmdHovered = cmdJumpReady && hoveredTaskId === task.id;

      return (
        <div key={task.id} data-task-id={task.id} data-task-depth={depth}>
          <div
            draggable={!cmdPressed}
            onMouseEnter={(e) => {
              e.stopPropagation();
              setHoveredTaskId(task.id);
            }}
            onMouseLeave={(e) => {
              e.stopPropagation();
              setHoveredTaskId((cur) => (cur === task.id ? null : cur));
            }}
            onDragStart={(e) => {
              e.stopPropagation();
              setDraggedTaskId(task.id);
              e.dataTransfer.effectAllowed = 'move';
              e.dataTransfer.setData('text/tether-task-id', task.id);
            }}
            onDragEnd={() => {
              setDraggedTaskId(null);
              setDropTargetTaskId(null);
            }}
            onDragOver={(e) => {
              if (!draggedTaskId || draggedTaskId === task.id) return;
              if (isDescendantOf(task.id, draggedTaskId)) return;
              e.preventDefault();
              e.stopPropagation();
              e.dataTransfer.dropEffect = 'move';
              if (dropTargetTaskId !== task.id) {
                setDropTargetTaskId(task.id);
              }
            }}
            onDragLeave={(e) => {
              if (dropTargetTaskId === task.id && !e.currentTarget.contains(e.relatedTarget as Node)) {
                setDropTargetTaskId(null);
              }
            }}
            onDrop={(e) => {
              e.preventDefault();
              e.stopPropagation();
              const srcId = draggedTaskId || e.dataTransfer.getData('text/tether-task-id');
              setDraggedTaskId(null);
              setDropTargetTaskId(null);
              if (srcId && srcId !== task.id && !isDescendantOf(task.id, srcId)) {
                setCollapsedParents((prev) => {
                  const next = new Set(prev);
                  next.delete(task.id);
                  return next;
                });
                onSetTaskParent(srcId, task.id);
              }
            }}
            onMouseDown={(e) => {
              if (isPrimaryModEvent(e, state.platform) && e.button === 0 && primarySession) {
                e.preventDefault();
              }
            }}
            onClick={(e) => {
              if (isPrimaryModEvent(e, state.platform) && e.button === 0 && primarySession) {
                e.preventDefault();
                e.stopPropagation();
                onResetCmdPressed();
                onCmdJumpUsed?.();
                void tetherBridge.focusSession(primarySession.id);
                return;
              }
              onSelectTask(task.id);
            }}
            title={
              cmdJumpReady
                ? t(lang, 'detail.cmd_jump_tooltip', { name: primarySessionName })
                : undefined
            }
            className={`surface-card cmd-card-transition group relative cursor-pointer overflow-hidden rounded-lg border ${
              isDropTarget
                ? 'border-[var(--accent)] bg-[var(--accent-soft)] ring-2 ring-[var(--accent)]'
                : cmdJumpReady
                ? isCmdHovered
                  ? 'cmd-jump-card cmd-jump-card-hovered'
                  : 'cmd-jump-card'
                : isFamilyLinked
                ? 'surface-card-family-highlight z-10'
                : isSelected
                ? 'border-[var(--accent-border)] ring-1 ring-[var(--accent-border)]'
                : 'border-[var(--border-subtle)] hover:border-[var(--border-strong)]'
            } ${
              cmdPressed && !primarySession
                ? 'opacity-40'
                : isFamilyDimmed && !cmdPressed
                ? 'opacity-55'
                : ''
            } ${compact ? 'px-2.5 py-2' : 'px-3 py-2'}`}
          >
            {isSelected && !isDropTarget && (
              <span className="pointer-events-none absolute left-0 top-1.5 bottom-1.5 w-[2.5px] rounded-r-full bg-[var(--accent)]" />
            )}

            {/* Drop hint badge when dragging another task onto this card */}
            {isDropTarget && (
              <div className="pointer-events-none absolute right-2 top-1.5 z-20 inline-flex items-center gap-1 rounded-md bg-[var(--accent)] px-1.5 py-0.5 text-[10px] font-medium text-white shadow-xs">
                <CornerDownRight className="h-2.5 w-2.5" />
                {t(lang, 'detail.drop_as_subtask')}
              </div>
            )}

            {/* Line 1: Unified GPU-composited swap between Task Title+Metadata and Session Name+Jump Pill */}
            <div className="relative -my-0.5 flex items-center justify-between gap-2 overflow-hidden py-0.5">
              {/* Normal Task Layer (stays in flow so card height & layout never shift) */}
              <div
                data-cmd-active={cmdJumpReady ? 'true' : 'false'}
                aria-hidden={cmdJumpReady || undefined}
                className="cmd-slot-layer cmd-slot-normal flex min-w-0 flex-1 items-center justify-between gap-2"
              >
                <div className="flex min-w-0 flex-1 items-center gap-1.5">
                  {visibleChildren.length > 0 && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleParentCollapsed(task.id);
                      }}
                      className="flex h-4 w-4 shrink-0 items-center justify-center rounded text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                    >
                      {isCollapsed ? (
                        <ChevronRight className="h-3.5 w-3.5" />
                      ) : (
                        <ChevronDown className="h-3.5 w-3.5" />
                      )}
                    </button>
                  )}

                  {/* In List mode, status dot is essential; in Kanban, column already denotes status */}
                  {!compact && (
                    <StatusDot status={task.status} pulse={task.status === 'in_progress'} />
                  )}

                  <span
                    title={task.title}
                    className={`block min-w-0 flex-1 truncate text-[13px] font-medium leading-snug tracking-[-0.005em] text-[var(--text-primary)] ${
                      task.status === 'done' ? 'line-through opacity-55' : ''
                    }`}
                  >
                    {task.title}
                  </span>
                </div>

                {/* Compact inline status & metadata row */}
                <div className="flex shrink-0 items-center gap-1.5">
                  {primarySession && (!compact || primaryState === 'failed') && (
                    <SessionStateBadge lang={lang} state={primaryState ?? primarySession.state} />
                  )}
                  {boundSessions.length > 1 &&
                    (!compact || primaryState === 'failed' ? (
                      <span className="font-mono text-[10px] font-medium tabular-nums text-[var(--text-muted)]">
                        +{boundSessions.length - 1}
                      </span>
                    ) : (
                      <span
                        title={`${t(lang, 'detail.sessions')}: ${boundSessions.length}`}
                        className="inline-flex items-center gap-0.5 rounded bg-[var(--bg-elevated)] px-1 py-[0.5px] font-mono text-[10px] font-medium tabular-nums text-[var(--text-muted)]"
                      >
                        <Link2 className="h-2.5 w-2.5" />
                        {boundSessions.length}
                      </span>
                    ))}
                  {project && !hideProjectPill && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        onEnterProject(project.id);
                      }}
                      title={t(lang, 'toolbar.enter_project')}
                      className="inline-flex max-w-[108px] items-center gap-1 truncate rounded border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-1.5 py-[0.5px] text-[10.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                    >
                      <span
                        className="h-1.5 w-1.5 shrink-0 rounded-full"
                        style={{ backgroundColor: resolveProjectColor(project.color_or_icon) }}
                      />
                      <span className="truncate">{project.name}</span>
                    </button>
                  )}
                  {subStats && subStats.total > 0 && (
                    <span
                      title={`${t(lang, 'detail.subtasks')}: ${subStats.done}/${subStats.total}`}
                      className="inline-flex items-center gap-0.5 rounded bg-[var(--bg-elevated)] px-1.5 py-[0.5px] font-mono text-[10px] font-medium tabular-nums text-[var(--text-secondary)]"
                    >
                      <CornerDownRight className="h-2.5 w-2.5 text-[var(--text-muted)]" />
                      {subStats.done > 0 ? `${subStats.done}/${subStats.total}` : subStats.total}
                    </span>
                  )}
                  {task.checklist.length > 0 && (
                    <span className="inline-flex items-center gap-0.5 font-mono text-[10px] tabular-nums text-[var(--text-muted)]">
                      <CheckSquare className="h-2.5 w-2.5" />
                      {doneChecks}/{task.checklist.length}
                    </span>
                  )}
                  {dueStr && (
                    <span className="inline-flex items-center gap-0.5 font-mono text-[10px] tabular-nums text-[var(--text-muted)]">
                      <Calendar className="h-2.5 w-2.5" />
                      {dueStr}
                    </span>
                  )}
                  {!compact &&
                    visibleTags.slice(0, 2).map((tag) => (
                      <span key={tag} className="text-[10.5px] text-[var(--text-muted)]">
                        #{tag}
                      </span>
                    ))}
                  <PriorityBadge lang={lang} priority={task.priority} />
                </div>
              </div>

              {/* Cmd-Jump Overlay Layer (simultaneous glide with zero blank frame or width jitter) */}
              {primarySession && (
                <div
                  data-cmd-active={cmdJumpReady ? 'true' : 'false'}
                  aria-hidden={!cmdJumpReady || undefined}
                  className="cmd-slot-layer cmd-slot-jump pointer-events-none absolute inset-0 flex items-center justify-between gap-2"
                >
                  <div className="flex min-w-0 flex-1 items-center gap-1.5 text-[13px] font-semibold leading-snug tracking-[-0.005em] text-[var(--accent-fg)]">
                    <ArrowUpRight
                      className={`h-3.5 w-3.5 shrink-0 transition-transform duration-200 ease-out ${
                        isCmdHovered ? 'translate-x-[1px] -translate-y-[1px]' : ''
                      }`}
                    />
                    <span className="min-w-0 truncate">{primarySessionName}</span>
                  </div>

                  <span
                    className={`inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-[2px] text-[10.5px] font-semibold transition-colors duration-150 ${
                      isCmdHovered
                        ? 'bg-[var(--accent)] text-white shadow-xs'
                        : 'border border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                    }`}
                  >
                    <ExternalLink className="h-2.5 w-2.5 shrink-0" />
                    <span>{t(lang, 'detail.cmd_jump_pill')}</span>
                    {boundSessions.length > 1 && (
                      <span className="ml-0.5 font-mono text-[9.5px] opacity-80">
                        +{boundSessions.length - 1}
                      </span>
                    )}
                  </span>
                </div>
              )}
            </div>

            {/* Line 2 (Optional): Lightweight parent indicator (↳ parent) and/or truncated note */}
            {(parentForBreadcrumb || notePreview) && (
              <div
                className={`mt-0.5 flex min-w-0 items-center gap-1.5 text-[11.5px] leading-snug text-[var(--text-muted)] transition-opacity duration-200 ${
                  visibleChildren.length > 0 ? 'pl-[22px]' : !compact ? 'pl-[13px]' : ''
                } ${cmdJumpReady ? 'opacity-55' : ''}`}
              >
                {parentForBreadcrumb && (
                  <span
                    title={`${t(lang, 'detail.parent_task')}: ${parentForBreadcrumb.title}`}
                    className={`inline-flex shrink-0 items-center gap-0.5 transition-colors ${
                      isFamilyLinked
                        ? 'font-medium text-[var(--accent-fg)]'
                        : 'text-[var(--text-muted)]/90'
                    }`}
                  >
                    <CornerDownRight className="h-2.5 w-2.5 shrink-0 stroke-[1.75]" />
                    <span className="max-w-[140px] truncate">{parentForBreadcrumb.title}</span>
                  </span>
                )}
                {parentForBreadcrumb && notePreview && (
                  <span className="shrink-0 opacity-40">·</span>
                )}
                {notePreview && (
                  <span
                    className={`inline-flex min-w-0 flex-1 items-center gap-1 ${
                      showingMilestones ? 'text-[var(--text-secondary)]' : ''
                    }`}
                  >
                    {showingMilestones && (
                      <Flag className="h-2.5 w-2.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                    )}
                    <span className="min-w-0 flex-1 truncate">{notePreview}</span>
                  </span>
                )}
              </div>
            )}

            {/* Feathered gradient mask + unified floating action capsule on hover (smoothly dissolves during Cmd-Jump mode) */}
            <div
              style={{
                background:
                  'linear-gradient(to right, transparent 0%, var(--bg-surface) 28px, var(--bg-surface) 100%)',
              }}
              className={`pointer-events-none absolute inset-y-0 right-0 flex items-center pl-8 pr-2 opacity-0 transition-opacity duration-150 ${
                cmdPressed ? '' : 'group-hover:pointer-events-auto group-hover:opacity-100'
              }`}
            >
              <div
                className={`flex translate-x-1 items-center gap-0.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-0.5 shadow-[0_2px_8px_rgba(15,23,42,0.08)] transition-transform duration-150 ease-out dark:shadow-[0_2px_10px_rgba(0,0,0,0.42)] ${
                  cmdPressed ? '' : 'group-hover:translate-x-0'
                }`}
              >
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    onOpenBindSession(task);
                  }}
                  title={t(lang, 'bind_session.open_modal')}
                  className="flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-secondary)] transition hover:bg-[var(--accent-soft)] hover:text-[var(--accent-fg)]"
                >
                  <Link2 className="h-3.5 w-3.5" />
                </button>
                {task.parent_task_id && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      onSetTaskParent(task.id, null);
                    }}
                    title={t(lang, 'detail.unmount_subtask')}
                    className="flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                  >
                    <ArrowUpLeft className="h-3.5 w-3.5" />
                  </button>
                )}
                {boundSessions.length > 0 && (
                  <motion.button
                    whileTap={{ scale: 0.92 }}
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      onQuickFocus(task.id);
                    }}
                    title={t(lang, 'detail.focus_with_cmd_hint')}
                    className="flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                  >
                    <ExternalLink className="h-3.5 w-3.5" />
                  </motion.button>
                )}
                {task.status !== 'done' && task.status !== 'archived' && (
                  <motion.button
                    whileTap={{ scale: 0.9 }}
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      onQuickMarkDone(task.id);
                    }}
                    title={t(lang, 'detail.mark_done')}
                    className="flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-secondary)] transition hover:bg-emerald-500/12 hover:text-emerald-600 dark:hover:text-emerald-400"
                  >
                    <Check className="h-3.5 w-3.5" />
                  </motion.button>
                )}
              </div>
            </div>
          </div>

          {/* Nested Subtasks (macOS Reminders-style indented tree) */}
          {visibleChildren.length > 0 && !isCollapsed && depth < 4 && (
            <div className="mt-1 ml-3.5 space-y-1 border-l border-[var(--border-subtle)] pl-2.5">
              {visibleChildren.map((child) => renderNode(child, depth + 1))}
            </div>
          )}
        </div>
      );
    };

    return roots.map((root) => renderNode(root, 0));
  };

  const hasAnyJumpableTask = useMemo(
    () =>
      tasks.some((tk) =>
        (sessionsByTask.get(tk.id) ?? []).some((s) => !isSessionIgnoredForTask(s, tk.id))
      ),
    [tasks, sessionsByTask]
  );

  return (
    <section className="relative flex h-full min-w-0 flex-1 flex-col bg-[var(--bg-canvas)]">
      {/* Row 1: Full-Width 48px Context Header (stays 100% stationary when toggling List <-> Board) */}
      <header
        onMouseDown={(e) => {
          if ((e.target as HTMLElement).closest('button, input, select')) return;
          void tetherBridge.startWindowDrag();
        }}
        className="flex h-[48px] shrink-0 items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4"
      >
        <div className="flex min-w-0 items-center gap-2">
          {activeProject ? (
            <>
              <ProjectBadgeIcon
                name={activeProject.name}
                colorOrIcon={activeProject.color_or_icon}
                size="md"
              />
              <h1 className="truncate text-[14.5px] font-semibold tracking-tight text-[var(--text-primary)]">
                {activeProject.name}
              </h1>
              {isMacPlatform(state.platform) &&
                (activeProjectMapping ? (
                  <button
                    type="button"
                    onClick={() => onSyncProjectReminders(activeProject.id)}
                    title={`${t(lang, 'toolbar.reminders_linked')}: ${activeProjectMapping.reminder_list_name} — ${t(lang, 'toolbar.sync_now')}`}
                    className="inline-flex shrink-0 items-center gap-1 rounded-md border border-emerald-500/30 bg-emerald-500/[0.09] px-2 py-0.5 text-[11px] font-medium text-emerald-700 transition hover:border-emerald-500/50 dark:text-emerald-300"
                  >
                    <RefreshCw
                      className={`h-3 w-3 ${state.reminders?.is_syncing ? 'animate-spin' : ''}`}
                    />
                    <span>{t(lang, 'toolbar.reminders_linked')}</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={onOpenRemindersSettings}
                    title={t(lang, 'toolbar.link_reminders')}
                    className="inline-flex shrink-0 items-center gap-1 rounded-md border border-dashed border-[var(--border-strong)] px-1.5 py-0.5 text-[11px] text-[var(--text-muted)] transition hover:border-[var(--accent-border)] hover:text-[var(--accent-fg)]"
                  >
                    <ListChecks className="h-3 w-3" />
                    <span className="hidden xl:inline">{t(lang, 'toolbar.link_reminders')}</span>
                  </button>
                ))}
              <button
                type="button"
                onClick={() => onEditProject(activeProject)}
                title={t(lang, 'toolbar.edit_project')}
                className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                <Pencil className="h-3 w-3" />
              </button>
            </>
          ) : (
            <>
              {projectScope.kind === 'inbox' ? (
                <Inbox className="h-4 w-4 shrink-0 text-[var(--accent)]" />
              ) : (
                <Layers className="h-4 w-4 shrink-0 text-[var(--accent)]" />
              )}
              <h1 className="truncate text-[14.5px] font-semibold tracking-tight text-[var(--text-primary)]">
                {projectScope.kind === 'inbox' ? t(lang, 'nav.inbox') : t(lang, 'nav.all_projects')}
              </h1>
              <span className="rounded-md bg-[var(--bg-elevated)] px-1.5 py-0.5 font-mono text-[11px] font-medium tabular-nums text-[var(--text-secondary)]">
                {tasks.length}
              </span>
            </>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {/* Animated Sliding List / Board Toggle — pinned in place across view switches */}
          <div className="flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0.5">
            {(
              [
                { mode: 'list' as TaskViewMode, icon: <LayoutList className="h-3.5 w-3.5" />, label: t(lang, 'toolbar.list') },
                { mode: 'board' as TaskViewMode, icon: <Kanban className="h-3.5 w-3.5" />, label: t(lang, 'toolbar.board') },
              ] as const
            ).map((item) => {
              const active = viewMode === item.mode;
              return (
                <button
                  key={item.mode}
                  type="button"
                  onClick={() => onChangeViewMode(item.mode)}
                  title={item.label}
                  className={`relative inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11.5px] font-medium transition ${
                    active
                      ? 'text-[var(--accent-fg)] font-semibold'
                      : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  {active && (
                    <motion.span
                      layoutId="view-mode-pill"
                      transition={SPRING_PILL}
                      className="absolute inset-0 rounded-md bg-[var(--bg-surface)] shadow-2xs ring-1 ring-[var(--border-subtle)]"
                    />
                  )}
                  <span className="relative z-10 flex items-center gap-1">
                    {item.icon}
                    <span>{item.label}</span>
                  </span>
                </button>
              );
            })}
          </div>

          {/* Cobalt Primary CTA */}
          <motion.button
            whileTap={{ scale: 0.96 }}
            type="button"
            onClick={onOpenNewTask}
            className="btn-primary inline-flex h-7.5 shrink-0 items-center gap-1.5 rounded-lg px-3 text-[12px] font-medium"
          >
            <Plus className="h-3.5 w-3.5" />
            <span>{t(lang, 'toolbar.new_task')}</span>
          </motion.button>
        </div>
      </header>

      {/* Row 2: Full-Width 40px Orthogonal Multi-Select Status Bar (never shifts on List <-> Board switch) */}
      <div className="flex h-[40px] shrink-0 items-center gap-1 overflow-x-auto border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5">
        {STATUS_TABS.map((tab) => {
          const isAllTab = tab.id === 'all';
          const active = isAllTab
            ? selectedStatuses.length === 0
            : selectedStatuses.includes(tab.id as TaskStatus);
          const cnt = statusCounts[tab.id];
          const isAttentionBadge = tab.id === 'attention' && cnt > 0;
          return (
            <button
              key={tab.id}
              type="button"
              data-status-tab={tab.id}
              data-active={active ? 'true' : 'false'}
              onClick={() =>
                isAllTab ? onClearStatuses() : onToggleStatusFilter(tab.id as TaskStatus)
              }
              className={`inline-flex shrink-0 items-center gap-1.5 rounded-lg border px-2.5 py-1 text-[11.5px] transition ${
                active
                  ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] font-semibold text-[var(--accent-fg)]'
                  : 'border-transparent font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
              }`}
            >
              {tab.dotColor && (
                <span className="relative inline-flex h-[5.5px] w-[5.5px] shrink-0 items-center justify-center">
                  {tab.pulse && cnt > 0 && (
                    <span className={`animate-pulse-ring absolute inline-flex h-full w-full rounded-full ${tab.dotColor}`} />
                  )}
                  <span className={`relative inline-flex h-[5.5px] w-[5.5px] rounded-full ${tab.dotColor}`} />
                </span>
              )}
              <span>{t(lang, tab.labelKey)}</span>
              {cnt > 0 && (
                <span
                  className={`rounded px-1 py-[0.5px] font-mono text-[10px] tabular-nums ${
                    isAttentionBadge
                      ? 'bg-amber-500/15 font-semibold text-amber-700 dark:text-amber-300'
                      : active
                      ? 'text-[var(--accent-fg)]/85'
                      : 'text-[var(--text-muted)]'
                  }`}
                >
                  {cnt}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {/* Unified Split Workspace Body: Middle Content (left) + Docked/Overlay Detail Inspector (right) */}
      <div className="relative flex min-h-0 flex-1 overflow-hidden">
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden bg-[var(--bg-canvas)]">
          {/* Row 3: 42px Search, Sort & Group-by-Project Sub-bar (aligned flush with TaskDetail action header) */}
          <div className="flex shrink-0 flex-col border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
            <div className="flex h-[42px] items-center gap-2 px-4">
              <div className="relative flex min-w-0 flex-1 items-center">
                <Search className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
                <input
                  ref={searchInputRef}
                  type="text"
                  value={searchText}
                  onChange={(e) => onChangeSearch(e.target.value)}
                  placeholder={t(lang, 'toolbar.search')}
                  className="h-7.5 w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] pl-8 pr-7 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] shadow-2xs transition focus:border-[var(--accent-border)] focus:outline-none focus:ring-2 focus:ring-[var(--ring-focus)]"
                />
                {searchText && (
                  <button
                    type="button"
                    onClick={() => onChangeSearch('')}
                    className="absolute right-2 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                )}
              </div>

              {/* Compact Multi-Facet Filter Popover (Priority + Quick Attribute Toggles) */}
              <div ref={filterPopoverRef} className="relative shrink-0">
                <button
                  type="button"
                  onClick={() => setFilterOpen((v) => !v)}
                  className={`inline-flex h-7.5 items-center gap-1.5 rounded-lg border px-2.5 text-[11.5px] font-medium transition ${
                    activeFilterCount > 0 || filterOpen
                      ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                      : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] shadow-2xs hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  <SlidersHorizontal className="h-3.5 w-3.5" />
                  <span className="hidden sm:inline">{t(lang, 'toolbar.filter')}</span>
                  {activeFilterCount > 0 && (
                    <span className="flex h-4 min-w-[16px] items-center justify-center rounded-full bg-[var(--accent)] px-1 font-mono text-[10px] font-semibold text-white">
                      {activeFilterCount}
                    </span>
                  )}
                </button>

                {filterOpen && (
                  <div className="absolute right-0 top-9 z-40 w-[236px] rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-3 shadow-xl space-y-3">
                    <div>
                      <div className="mb-1.5 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                        {t(lang, 'toolbar.filter.priority')}
                      </div>
                      <div className="grid grid-cols-4 gap-1">
                        {ALL_PRIORITIES.map((p) => {
                          const on = priorityFilters.includes(p);
                          return (
                            <button
                              key={p}
                              type="button"
                              onClick={() => onTogglePriorityFilter(p)}
                              className={`rounded-lg border py-1 font-mono text-[11px] font-semibold transition ${
                                on
                                  ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                                  : 'border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                              }`}
                            >
                              {t(lang, `priority.short.${p}`)}
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <div>
                      <div className="mb-1.5 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                        {t(lang, 'toolbar.filter.attributes')}
                      </div>
                      <div className="space-y-1.5">
                        {(
                          [
                            { key: 'hasSession' as const, label: t(lang, 'toolbar.filter.has_session') },
                            { key: 'hasSubtasks' as const, label: t(lang, 'toolbar.filter.has_subtasks') },
                            { key: 'hasDueDate' as const, label: t(lang, 'toolbar.filter.has_due_date') },
                          ] as const
                        ).map((item) => (
                          <label
                            key={item.key}
                            className="flex cursor-pointer items-center gap-2 rounded-lg px-1.5 py-1 text-[12px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                          >
                            <input
                              type="checkbox"
                              checked={quickFilters[item.key]}
                              onChange={(e) =>
                                onChangeQuickFilters({
                                  ...quickFilters,
                                  [item.key]: e.target.checked,
                                })
                              }
                              className="h-3.5 w-3.5 rounded accent-[var(--accent)]"
                            />
                            <span>{item.label}</span>
                          </label>
                        ))}
                      </div>
                    </div>

                    {activeFilterCount > 0 && (
                      <div className="border-t border-[var(--border-subtle)] pt-2">
                        <button
                          type="button"
                          onClick={() => {
                            onClearAllFilters();
                            setFilterOpen(false);
                          }}
                          className="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] py-1 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                        >
                          {t(lang, 'toolbar.clear_filters')}
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>

              {canGroupByProject && viewMode === 'list' && (
                <motion.button
                  whileTap={{ scale: 0.96 }}
                  type="button"
                  onClick={onToggleGroupByProject}
                  title={t(lang, 'toolbar.group_by_project')}
                  className={`inline-flex h-7.5 shrink-0 items-center gap-1.5 rounded-lg border px-2.5 text-[11.5px] font-medium transition ${
                    groupByProject
                      ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)]'
                      : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                  }`}
                >
                  <FolderKanban className="h-3.5 w-3.5" />
                  <span className="hidden sm:inline">{t(lang, 'toolbar.group_by_project')}</span>
                </motion.button>
              )}

              {/* Sort Field + Asc/Desc Direction Toggle */}
              <div className="inline-flex h-7.5 shrink-0 items-center overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] shadow-2xs transition hover:border-[var(--border-strong)]">
                <div className="relative flex h-full items-center">
                  <select
                    value={sortOption}
                    onChange={(e) => onChangeSort(e.target.value as TaskSortOption)}
                    className="h-full appearance-none border-0 bg-transparent pl-2.5 pr-6.5 text-[11.5px] font-medium text-[var(--text-secondary)] focus:outline-none"
                  >
                    <option value="priority">{t(lang, 'toolbar.sort.priority')}</option>
                    <option value="updatedAt">{t(lang, 'toolbar.sort.updatedAt')}</option>
                    <option value="createdAt">{t(lang, 'toolbar.sort.createdAt')}</option>
                    <option value="dueDate">{t(lang, 'toolbar.sort.dueDate')}</option>
                    <option value="title">{t(lang, 'toolbar.sort.title')}</option>
                  </select>
                  <ChevronDown className="pointer-events-none absolute right-1.5 h-3.5 w-3.5 text-[var(--text-muted)]" />
                </div>
                <button
                  type="button"
                  onClick={onToggleSortDirection}
                  title={t(lang, sortDirection === 'asc' ? 'toolbar.sort.asc' : 'toolbar.sort.desc')}
                  className="flex h-full w-7 items-center justify-center border-l border-[var(--border-subtle)] text-[var(--text-secondary)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                >
                  {sortDirection === 'asc' ? (
                    <ArrowUp className="h-3.5 w-3.5" />
                  ) : (
                    <ArrowDown className="h-3.5 w-3.5" />
                  )}
                </button>
              </div>
            </div>

            {/* Multi-select project filter chips inside All Projects */}
            <AnimatePresence initial={false}>
              {projectScope.kind === 'all' && projectSliceChips.length > 1 && (
                <motion.div
                  initial={{ opacity: 0, height: 0 }}
                  animate={{ opacity: 1, height: 'auto' }}
                  exit={{ opacity: 0, height: 0 }}
                  transition={{ duration: 0.16, ease: EASE_SWIFT }}
                  className="overflow-hidden"
                >
                  <div className="flex items-center gap-1.5 overflow-x-auto px-4 pb-2 pt-0.5">
                    <button
                      type="button"
                      onClick={onClearStatusProjectFilters}
                      className={`inline-flex shrink-0 items-center gap-1 rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition ${
                        statusProjectFilters.length === 0
                          ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)] font-semibold'
                          : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                      }`}
                    >
                      {t(lang, 'toolbar.project_filter_all')}
                    </button>
                    {projectSliceChips.map((chip) => {
                      const active = statusProjectFilters.includes(chip.id);
                      return (
                        <button
                          key={chip.id}
                          type="button"
                          onClick={() => onToggleStatusProjectFilter(chip.id)}
                          className={`inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition ${
                            active
                              ? 'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent-fg)] font-semibold'
                              : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]'
                          }`}
                        >
                          {active ? (
                            <Check className="h-2.5 w-2.5 shrink-0 stroke-[2.75] text-[var(--accent)]" />
                          ) : chip.color ? (
                            <span
                              className="h-1.5 w-1.5 rounded-full"
                              style={{ backgroundColor: chip.color }}
                            />
                          ) : (
                            <Inbox className="h-2.5 w-2.5 text-[var(--text-muted)]" />
                          )}
                          <span className="max-w-[120px] truncate">{chip.name}</span>
                          <span
                            className={`font-mono text-[10px] tabular-nums ${
                              active ? 'text-[var(--accent-fg)]/80' : 'text-[var(--text-muted)]'
                            }`}
                          >
                            {chip.count}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </motion.div>
              )}
            </AnimatePresence>
          </div>

          {/* Main Content Area — atomic single-frame render (zero mode="wait" double-refresh!) */}
          {tasks.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
              <EmptyIconCircle icon={<Sparkles className="h-4.5 w-4.5" />} />
              <h2 className="text-[14.5px] font-semibold text-[var(--text-primary)]">{t(lang, 'empty.tasks.title')}</h2>
              <p className="mt-1 max-w-[300px] text-[12.5px] leading-relaxed text-[var(--text-muted)]">
                {t(lang, 'empty.tasks.subtitle')}
              </p>
              <div className="mt-4 flex items-center gap-2">
                {hasAnyFilterApplied && (
                  <button
                    type="button"
                    onClick={onClearAllFilters}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-2 text-[12.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                  >
                    <X className="h-3.5 w-3.5" />
                    {t(lang, 'toolbar.clear_filters')}
                  </button>
                )}
                <motion.button
                  whileTap={{ scale: 0.96 }}
                  type="button"
                  onClick={onOpenNewTask}
                  className="btn-primary inline-flex items-center gap-1.5 rounded-lg px-3.5 py-2 text-[12.5px] font-medium"
                >
                  <Plus className="h-3.5 w-3.5" />
                  {t(lang, 'toolbar.new_task')}
                </motion.button>
              </div>
            </div>
          ) : viewMode === 'list' ? (
            <div className="flex-1 overflow-y-auto p-3.5">
              {groupByProject && canGroupByProject ? (
                <div className="space-y-5">
                  {groupedSections.map(([groupKey, group]) => (
                    <div key={groupKey} className="space-y-2">
                      <div className="flex items-center justify-between px-1">
                        <div className="flex items-center gap-2 min-w-0">
                          {group.project ? (
                            <ProjectBadgeIcon
                              name={group.project.name}
                              colorOrIcon={group.project.color_or_icon}
                              size="sm"
                            />
                          ) : (
                            <span className="flex h-5 w-5 items-center justify-center rounded-[5px] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-muted)]">
                              <Inbox className="h-3 w-3" />
                            </span>
                          )}
                          <span className="truncate text-[12.5px] font-semibold text-[var(--text-primary)]">
                            {group.project ? group.project.name : t(lang, 'nav.inbox')}
                          </span>
                          <span className="font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
                            {group.tasks.length}
                          </span>
                          {group.project && remindersMapByProject.has(group.project.id) && (
                            <ListChecks className="h-3 w-3 text-emerald-500/80" />
                          )}
                        </div>
                        {group.project && (
                          <button
                            type="button"
                            onClick={() => onEnterProject(group.project!.id)}
                            className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] font-medium text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                          >
                            <span>{t(lang, 'toolbar.enter_project')}</span>
                            <ArrowRight className="h-3 w-3" />
                          </button>
                        )}
                      </div>
                      <div className="space-y-1.5">
                        {renderTaskTree(group.tasks, false, true)}
                      </div>
                    </div>
                  ))}
                </div>
              ) : (
                <div className="space-y-1.5">
                  {renderTaskTree(tasks, false, hideCardProjectPill)}
                </div>
              )}
            </div>
          ) : (
            (() => {
              const rawBoardColumns: TaskStatus[] =
                selectedStatuses.length === 0
                  ? BOARD_DEFAULT_COLUMNS
                  : BOARD_ALL_ORDER.filter((s) => selectedStatuses.includes(s));

              const colTasksMap = new Map<TaskStatus, TodoTask[]>(
                rawBoardColumns.map((colStatus) => [
                  colStatus,
                  tasks.filter((tk) => tk.status === colStatus),
                ])
              );

              // Auto-hide empty lanes in default view (explicitly selected statuses in Row 2 still show)
              const nonEmptyColumns = rawBoardColumns.filter(
                (st) => (colTasksMap.get(st)?.length ?? 0) > 0
              );
              const boardColumns =
                selectedStatuses.length === 0 && nonEmptyColumns.length > 0
                  ? nonEmptyColumns
                  : rawBoardColumns;

              const colAccent: Record<TaskStatus, string> = {
                backlog: 'border-t-slate-400/80',
                attention: 'border-t-amber-500',
                in_progress: 'border-t-blue-600 dark:border-t-blue-400',
                blocked: 'border-t-violet-500 dark:border-t-violet-400',
                in_review: 'border-t-emerald-500',
                done: 'border-t-teal-500/70',
                archived: 'border-t-slate-400/40',
              };

              const colCount = boardColumns.length;
              const collapsedCount = boardColumns.filter((st) => collapsedLanes.has(st)).length;
              const expandedCount = colCount - collapsedCount;
              const isSingleCol = colCount === 1;
              const availableForExpanded = boardSize.width - 28 - collapsedCount * 56;
              const fitsFlexSingleRow =
                expandedCount === 0 ||
                (expandedCount === 1 && availableForExpanded >= 240) ||
                (expandedCount >= 2 &&
                  expandedCount <= 4 &&
                  availableForExpanded >= expandedCount * 215);
              const useMultiRowGrid =
                collapsedCount === 0 &&
                !isSingleCol &&
                !fitsFlexSingleRow &&
                boardSize.height >= 460;
              const multiRowGridCols =
                colCount >= 5 && boardSize.width >= 820
                  ? 'grid-cols-3'
                  : boardSize.width >= 460
                  ? 'grid-cols-2'
                  : 'grid-cols-1';

              const wrapperClass = useMultiRowGrid
                ? `grid flex-1 ${multiRowGridCols} auto-rows-[minmax(220px,1fr)] gap-3 overflow-y-auto p-3.5`
                : fitsFlexSingleRow
                ? 'flex flex-1 gap-3 overflow-hidden p-3.5'
                : 'flex flex-1 gap-3 overflow-x-auto p-3.5';

              const expandedColSizeClass = useMultiRowGrid
                ? 'min-h-[220px] min-w-0'
                : isSingleCol
                ? 'h-full w-full max-w-[560px]'
                : fitsFlexSingleRow
                ? expandedCount === 1
                  ? 'h-full flex-1 max-w-[640px] min-w-[240px]'
                  : 'h-full flex-1 min-w-0'
                : 'h-full w-[268px] shrink-0';

              return (
                <div ref={boardContainerRef} className={wrapperClass}>
                  {boardColumns.map((colStatus) => {
                    const colTasks = colTasksMap.get(colStatus) ?? [];
                    const isLaneCollapsed = collapsedLanes.has(colStatus);

                    if (isLaneCollapsed) {
                      return (
                        <button
                          key={colStatus}
                          type="button"
                          data-board-col={colStatus}
                          data-board-collapsed="true"
                          onClick={() => toggleLaneCollapsed(colStatus)}
                          title={`${t(lang, 'board.expand_lane', { name: statusLabel(lang, colStatus) })} (${colTasks.length})`}
                          className={`group flex h-full w-[44px] shrink-0 flex-col items-center gap-2.5 overflow-hidden rounded-xl border border-t-[2.5px] border-[var(--border-subtle)] bg-[var(--bg-rail)]/80 px-1.5 py-2.5 transition-colors hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface)] ${colAccent[colStatus]}`}
                        >
                          <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] transition-colors group-hover:bg-[var(--bg-hover)] group-hover:text-[var(--text-primary)]">
                            <ChevronsRight className="h-3.5 w-3.5" />
                          </span>
                          <StatusDot status={colStatus} pulse={colStatus === 'in_progress'} />
                          <span className="rounded-md bg-[var(--bg-surface)] px-1.5 py-[1px] font-mono text-[10.5px] font-medium tabular-nums text-[var(--text-secondary)]">
                            {colTasks.length}
                          </span>
                          <span
                            style={{ writingMode: 'vertical-rl' }}
                            className="mt-0.5 select-none text-[12px] font-semibold tracking-wide text-[var(--text-secondary)] transition-colors group-hover:text-[var(--text-primary)]"
                          >
                            {statusLabel(lang, colStatus)}
                          </span>
                        </button>
                      );
                    }

                    return (
                      <div
                        key={colStatus}
                        data-board-col={colStatus}
                        className={`flex flex-col overflow-hidden rounded-xl border border-t-[2.5px] border-[var(--border-subtle)] bg-[var(--bg-rail)]/80 ${colAccent[colStatus]} ${expandedColSizeClass}`}
                      >
                        <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-3 py-2.5">
                          <div className="flex min-w-0 items-center gap-2">
                            <StatusDot status={colStatus} pulse={false} />
                            <span className="truncate text-[12.5px] font-semibold text-[var(--text-primary)]">
                              {statusLabel(lang, colStatus)}
                            </span>
                          </div>
                          <div className="flex shrink-0 items-center gap-1">
                            <span className="rounded-md bg-[var(--bg-surface)] px-1.5 py-[1px] font-mono text-[11px] font-medium tabular-nums text-[var(--text-secondary)]">
                              {colTasks.length}
                            </span>
                            <button
                              type="button"
                              onClick={() => toggleLaneCollapsed(colStatus)}
                              title={t(lang, 'board.collapse_lane')}
                              aria-label={t(lang, 'board.collapse_lane')}
                              className="flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                            >
                              <ChevronsLeft className="h-3.5 w-3.5" />
                            </button>
                          </div>
                        </div>
                        <div className="flex-1 space-y-1.5 overflow-y-auto p-2">
                          {renderTaskTree(colTasks, true, hideCardProjectPill)}
                        </div>
                      </div>
                    );
                  })}
                </div>
              );
            })()
          )}
        </div>

        {/* Right Detail Slot (smooth docked pane in List mode, slide-over drawer in Board mode) */}
        {detailSlot}
      </div>

      {/* Floating Cmd-Jump Hint Bar */}
      <AnimatePresence>
        {cmdPressed && hasAnyJumpableTask && (
          <motion.div
            key="cmd-jump-floating-hint"
            initial={{ opacity: 0, y: 12, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1, transition: SPRING_PILL }}
            exit={{ opacity: 0, y: 8, scale: 0.97, transition: { duration: 0.14, ease: EASE_SWIFT } }}
            className="pointer-events-none absolute bottom-4 left-1/2 z-40 -translate-x-1/2"
          >
            <div className="inline-flex items-center gap-2 rounded-full border border-[var(--accent-border)] bg-[var(--bg-surface)]/95 px-3.5 py-1.5 text-[11.5px] font-medium text-[var(--accent-fg)] shadow-lg backdrop-blur-md">
              <ArrowUpRight className="h-3.5 w-3.5 shrink-0" />
              <span>{t(lang, 'detail.cmd_jump_hint')}</span>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </section>
  );
};
