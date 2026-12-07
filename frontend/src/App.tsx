import React, { useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, MotionConfig, motion } from 'framer-motion';
import { AlertTriangle, Download, Loader2, X } from 'lucide-react';
import { isNativeBridgeAvailable, onBridgeEvent, tetherBridge } from './bridge';
import { t } from './i18n';
import { isImeComposingEvent } from './utils/ime';
import {
  INBOX_PROJECT_KEY,
  isSessionBoundToTask,
  isSessionIgnoredForTask,
  sessionBoundTaskIds,
  sessionHintForTask,
  type AppStatePayload,
  type NavSection,
  type Project,
  type ProjectScope,
  type ProjectSortOption,
  type SettingsTab,
  type SidebarDestination,
  type SortDirection,
  type SurfaceMode,
  type TaskPriority,
  type TaskQuickFilters,
  type TaskSortOption,
  type TaskStatus,
  type TaskViewMode,
  type TodoTask,
  type UpdateCheckResult,
  type UpdateProgressEvent,
} from './types';
import {
  ALL_SIDEBAR_STATUS_ORDER,
  DEFAULT_SIDEBAR_STATUSES,
  Sidebar,
} from './components/Sidebar';
import { TaskListBoard } from './components/TaskListBoard';
import { TaskDetail } from './components/TaskDetail';
import { WildSessionsView } from './components/WildSessionsView';
import { SettingsView } from './components/SettingsView';
import { BindSessionModal, DispatchModal, NewTaskModal, ProjectModal } from './components/Modals';
import { OnboardingModal } from './components/OnboardingModal';
import { QuickAddSurface, QuickInboxPopover } from './components/PopoverAndQuickAdd';
import { CmdJumpTipToast } from './components/CmdJumpTipToast';
import { useCmdPressed } from './hooks/useCmdPressed';
import { useCmdJumpTip } from './hooks/useCmdJumpTip';
import { setRuntimePlatform } from './utils/platform';
import { defaultShortcutConfig, matchesShortcutEvent } from './utils/shortcuts';
import { EASE_SWIFT } from './motion';

function readStoredWidth(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return fallback;
    const n = Number(raw);
    if (Number.isFinite(n)) return Math.min(max, Math.max(min, n));
  } catch {
    // ignore storage errors
  }
  return fallback;
}

function readStoredSidebarStatuses(): TaskStatus[] {
  try {
    const raw = window.localStorage.getItem('tether.sidebarStatuses');
    if (!raw) return DEFAULT_SIDEBAR_STATUSES;
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      const valid = new Set<string>(ALL_SIDEBAR_STATUS_ORDER);
      return ALL_SIDEBAR_STATUS_ORDER.filter((st) => parsed.includes(st) && valid.has(st));
    }
  } catch {
    // ignore storage errors
  }
  return DEFAULT_SIDEBAR_STATUSES;
}

function readStoredBool(key: string, fallback: boolean): boolean {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw === 'true') return true;
    if (raw === 'false') return false;
  } catch {
    // ignore storage errors
  }
  return fallback;
}

function readStoredEnum<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw && (allowed as readonly string[]).includes(raw)) {
      return raw as T;
    }
  } catch {
    // ignore storage errors
  }
  return fallback;
}

const VALID_PROJECT_SORTS: readonly ProjectSortOption[] = ['recent', 'activeCount', 'attentionFirst', 'name'];
const VALID_TASK_SORTS: readonly TaskSortOption[] = ['priority', 'updatedAt', 'createdAt', 'dueDate', 'title'];
const VALID_SORT_DIRS: readonly SortDirection[] = ['asc', 'desc'];
const VALID_VIEW_MODES: readonly TaskViewMode[] = ['board', 'list'];

function defaultDirectionForTaskSort(opt: TaskSortOption): SortDirection {
  return opt === 'updatedAt' || opt === 'createdAt' ? 'desc' : 'asc';
}

const SplitResizeHandle: React.FC<{
  side: 'left' | 'right';
  cssVarName: '--sidebar-w' | '--detail-w';
  containerRef: React.RefObject<HTMLDivElement | null>;
  currentWidth: number;
  min: number;
  max: number;
  defaultWidth: number;
  onCommit: (next: number) => void;
}> = ({ side, cssVarName, containerRef, currentWidth, min, max, defaultWidth, onCommit }) => {
  const [dragging, setDragging] = useState(false);

  const onMouseDown = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const rawCss = containerRef.current?.style.getPropertyValue(cssVarName);
    const parsedCss = rawCss ? parseFloat(rawCss) : NaN;
    const startWidth = Number.isFinite(parsedCss) ? parsedCss : currentWidth;
    let latestWidth = startWidth;

    setDragging(true);
    containerRef.current?.setAttribute('data-resizing', 'true');
    document.body.style.cursor = 'col-resize';

    const onMove = (ev: MouseEvent) => {
      const delta = ev.clientX - startX;
      const candidate = side === 'left' ? startWidth + delta : startWidth - delta;
      latestWidth = Math.min(max, Math.max(min, Math.round(candidate)));
      containerRef.current?.style.setProperty(cssVarName, `${latestWidth}px`);
    };

    const onUp = () => {
      setDragging(false);
      containerRef.current?.removeAttribute('data-resizing');
      document.body.style.cursor = '';
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
      if (latestWidth !== currentWidth) {
        onCommit(latestWidth);
      }
    };

    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
  };

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      onMouseDown={onMouseDown}
      onDoubleClick={() => {
        containerRef.current?.style.setProperty(cssVarName, `${defaultWidth}px`);
        onCommit(defaultWidth);
      }}
      className="group relative z-20 -mx-[3px] w-[6px] shrink-0 cursor-col-resize select-none"
    >
      <div
        className={`mx-auto h-full w-[2px] transition-colors duration-150 ${
          dragging
            ? 'bg-[var(--accent)]'
            : 'bg-transparent group-hover:bg-[var(--accent)]/55'
        }`}
      />
    </div>
  );
};

function getSurfaceFromURL(): SurfaceMode {
  const params = new URLSearchParams(window.location.search);
  const s = params.get('surface');
  if (s === 'popover' || s === 'quickadd') return s;
  return 'main';
}

export const App: React.FC = () => {
  const surface = useMemo(() => getSurfaceFromURL(), []);
  const [state, setState] = useState<AppStatePayload | null>(null);

  // Navigation state: Single-select Sidebar Project Scope + Multi-select Statuses & All-Projects Project Chips
  const [navSection, setNavSection] = useState<NavSection>('tasks');
  const [projectScope, setProjectScope] = useState<ProjectScope>({ kind: 'all' });
  const [selectedStatuses, setSelectedStatuses] = useState<TaskStatus[]>([]);
  const [statusProjectFilters, setStatusProjectFilters] = useState<string[]>([]);
  const [groupByProject, setGroupByProject] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>('general');

  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<TaskViewMode>(() =>
    readStoredEnum('tether.viewMode', VALID_VIEW_MODES, 'board')
  );
  const [boardDetailOpen, setBoardDetailOpen] = useState(false);
  const [projectSort, setProjectSort] = useState<ProjectSortOption>(() =>
    readStoredEnum('tether.projectSort', VALID_PROJECT_SORTS, 'recent')
  );
  const [sortOption, setSortOption] = useState<TaskSortOption>(() =>
    readStoredEnum('tether.taskSort', VALID_TASK_SORTS, 'priority')
  );
  const [sortDirection, setSortDirection] = useState<SortDirection>(() =>
    readStoredEnum('tether.taskSortDir', VALID_SORT_DIRS, 'asc')
  );
  const [priorityFilters, setPriorityFilters] = useState<TaskPriority[]>([]);
  const [quickFilters, setQuickFilters] = useState<TaskQuickFilters>({
    hasSession: false,
    hasSubtasks: false,
    hasDueDate: false,
  });
  const [searchText, setSearchText] = useState('');

  const [showNewTask, setShowNewTask] = useState(false);
  const [showProjectModal, setShowProjectModal] = useState(false);
  const [editingProject, setEditingProject] = useState<Project | null>(null);
  const [dispatchTask, setDispatchTask] = useState<TodoTask | null>(null);
  const [bindSessionTask, setBindSessionTask] = useState<TodoTask | null>(null);
  const [showOnboarding, setShowOnboarding] = useState(false);
  const [updateCheckResult, setUpdateCheckResult] = useState<UpdateCheckResult | null>(null);
  const [isCheckingUpdate, setIsCheckingUpdate] = useState(false);
  const [isInstallingUpdate, setIsInstallingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] = useState<UpdateProgressEvent | null>(null);
  const [updateBannerDismissed, setUpdateBannerDismissed] = useState(false);
  const [cmdPressed, resetCmdPressed] = useCmdPressed();
  const cmdJumpTip = useCmdJumpTip();
  const onboardingCheckedRef = useRef(false);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const workspaceRootRef = useRef<HTMLDivElement | null>(null);

  // Draggable split pane widths (persisted to localStorage, live-updated via CSS vars during drag)
  const [sidebarWidth, setSidebarWidth] = useState(() =>
    readStoredWidth('tether.sidebarWidth', 244, 196, 360)
  );
  const [detailWidth, setDetailWidth] = useState(() =>
    readStoredWidth('tether.detailWidth', 400, 320, 560)
  );
  const [sidebarStatuses, setSidebarStatuses] = useState<TaskStatus[]>(readStoredSidebarStatuses);
  const [sidebarShowZero, setSidebarShowZero] = useState<boolean>(() =>
    readStoredBool('tether.sidebarShowZero', false)
  );

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.sidebarStatuses', JSON.stringify(sidebarStatuses));
    } catch {
      // ignore
    }
  }, [sidebarStatuses]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.sidebarShowZero', String(sidebarShowZero));
    } catch {
      // ignore
    }
  }, [sidebarShowZero]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.sidebarWidth', String(sidebarWidth));
    } catch {
      // ignore
    }
  }, [sidebarWidth]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.viewMode', viewMode);
    } catch {
      // ignore
    }
  }, [viewMode]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.detailWidth', String(detailWidth));
    } catch {
      // ignore
    }
  }, [detailWidth]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.projectSort', projectSort);
    } catch {
      // ignore
    }
  }, [projectSort]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.taskSort', sortOption);
    } catch {
      // ignore
    }
  }, [sortOption]);

  useEffect(() => {
    try {
      window.localStorage.setItem('tether.taskSortDir', sortDirection);
    } catch {
      // ignore
    }
  }, [sortDirection]);

  const toggleStatusProjectFilter = (id: string) => {
    setStatusProjectFilters((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id]
    );
  };

  const toggleStatusFilter = (st: TaskStatus) => {
    setNavSection('tasks');
    setSelectedStatuses((prev) =>
      prev.includes(st) ? prev.filter((item) => item !== st) : [...prev, st]
    );
    setBoardDetailOpen(false);
  };

  const handleChangeSortOption = (next: TaskSortOption) => {
    setSortOption(next);
    setSortDirection(defaultDirectionForTaskSort(next));
  };

  const applyLegacyDestination = (dest: SidebarDestination) => {
    switch (dest.kind) {
      case 'wildSessions':
        setNavSection('wildSessions');
        break;
      case 'settings':
        setNavSection('settings');
        break;
      case 'inbox':
        setNavSection('tasks');
        setProjectScope({ kind: 'inbox' });
        setStatusProjectFilters([]);
        break;
      case 'project':
        setNavSection('tasks');
        setProjectScope({ kind: 'project', projectId: dest.projectId });
        setStatusProjectFilters([]);
        break;
      case 'attention':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['attention']);
        break;
      case 'inProgress':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['in_progress']);
        break;
      case 'blocked':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['blocked']);
        break;
      case 'inReview':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['in_review']);
        break;
      case 'backlog':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['backlog']);
        break;
      case 'done':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['done']);
        break;
      case 'archived':
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses(['archived']);
        break;
      case 'all':
      default:
        setNavSection('tasks');
        setProjectScope({ kind: 'all' });
        setStatusProjectFilters([]);
        setSelectedStatuses([]);
        break;
    }
  };

  const applyState = (next: AppStatePayload) => {
    setRuntimePlatform(next.platform);
    setState(next);
    if (!onboardingCheckedRef.current && next.onboarding_completed === false) {
      onboardingCheckedRef.current = true;
      setShowOnboarding(true);
    } else if (next.onboarding_completed === true) {
      onboardingCheckedRef.current = true;
    }
    if (next.selected_destination) {
      applyLegacyDestination(next.selected_destination);
    }
    if (next.selected_task_id !== undefined) {
      setSelectedTaskId(next.selected_task_id);
    }
  };

  const handleCheckForUpdates = async (silent = false) => {
    if (isCheckingUpdate || isInstallingUpdate) return;
    if (!silent) setIsCheckingUpdate(true);
    try {
      const res = await tetherBridge.checkForUpdates();
      if (silent) {
        if (res.available) {
          setUpdateCheckResult(res);
          setUpdateBannerDismissed(false);
        }
      } else {
        setUpdateCheckResult(res);
        if (res.available) setUpdateBannerDismissed(false);
      }
    } catch (err) {
      if (!silent) {
        setUpdateCheckResult({
          current_version: state?.app_version ?? '0.1.0',
          available: false,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    } finally {
      if (!silent) setIsCheckingUpdate(false);
    }
  };

  const handleInstallUpdate = async () => {
    if (isInstallingUpdate) return;
    setIsInstallingUpdate(true);
    setUpdateProgress({ phase: 'downloading', downloaded: 0, total: null });
    try {
      const res = await tetherBridge.installUpdate();
      if (!res.ok) {
        setIsInstallingUpdate(false);
        setUpdateProgress(null);
        setUpdateCheckResult((prev) => ({
          current_version: prev?.current_version ?? state?.app_version ?? '0.1.0',
          available: prev?.available ?? true,
          version: prev?.version ?? null,
          error: res.error ?? 'Update failed',
        }));
      }
    } catch (err) {
      setIsInstallingUpdate(false);
      setUpdateProgress(null);
      setUpdateCheckResult((prev) => ({
        current_version: prev?.current_version ?? state?.app_version ?? '0.1.0',
        available: prev?.available ?? true,
        version: prev?.version ?? null,
        error: err instanceof Error ? err.message : String(err),
      }));
    }
  };

  useEffect(() => {
    void tetherBridge.getState().then(applyState);
    const unsub = onBridgeEvent((evt) => {
      if (evt.type === 'state' && evt.payload) {
        applyState(evt.payload as AppStatePayload);
      } else if (evt.type === 'newTodoRequested') {
        setShowNewTask(true);
      } else if (evt.type === 'navigate' && evt.payload) {
        const nav = evt.payload as { destination?: SidebarDestination; taskId?: string | null };
        if (nav.destination) applyLegacyDestination(nav.destination);
        if (nav.taskId !== undefined) setSelectedTaskId(nav.taskId);
      } else if (evt.type === 'updateProgress' && evt.payload) {
        setUpdateProgress(evt.payload as UpdateProgressEvent);
      }
    });
    return unsub;
  }, []);

  // Silent update check 3 seconds after launch inside native Tether.app
  useEffect(() => {
    if (!isNativeBridgeAvailable()) return;
    const timer = window.setTimeout(() => {
      void handleCheckForUpdates(true);
    }, 3000);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Sync dark/light class to <html>
  useEffect(() => {
    const theme = state?.effective_theme ?? 'dark';
    const root = document.documentElement;
    if (theme === 'dark') {
      root.classList.add('dark');
    } else {
      root.classList.remove('dark');
    }
  }, [state?.effective_theme]);

  // Customizable keyboard shortcuts inside Main window
  const activeShortcuts = useMemo(
    () => state?.shortcuts ?? defaultShortcutConfig(state?.platform),
    [state?.shortcuts, state?.platform]
  );

  useEffect(() => {
    if (surface !== 'main') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      if (document.body.dataset.recordingShortcut === 'true') return;
      if (matchesShortcutEvent(e, activeShortcuts.search)) {
        e.preventDefault();
        searchInputRef.current?.focus();
      } else if (matchesShortcutEvent(e, activeShortcuts.new_task)) {
        e.preventDefault();
        setShowNewTask(true);
      } else if (e.key === 'Escape') {
        const activeEl = document.activeElement as HTMLElement | null;
        const activeTag = (activeEl?.tagName ?? '').toLowerCase();
        const isTypingInForm =
          activeTag === 'input' || activeTag === 'textarea' || Boolean(activeEl?.isContentEditable);
        if (!isTypingInForm) {
          setShowNewTask(false);
          setShowProjectModal(false);
          setEditingProject(null);
          setDispatchTask(null);
          setBindSessionTask(null);
        }
        setBoardDetailOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [surface, activeShortcuts]);

  // Step 1: Tasks scoped to the active single-selected Sidebar Project / Inbox / All Projects
  const scopeTasks = useMemo(() => {
    if (!state) return [];
    switch (projectScope.kind) {
      case 'all':
        return state.tasks;
      case 'inbox':
        return state.tasks.filter((tk) => !tk.project_id);
      case 'project':
        return state.tasks.filter((tk) => tk.project_id === projectScope.projectId);
    }
  }, [state, projectScope]);

  // Step 2: Apply multi-select Statuses + All-Projects multi-select Project chips + Priority + Quick Filters + Search + Sort
  const filteredTasks = useMemo(() => {
    if (!state) return [];
    const statusSet = new Set(selectedStatuses);
    let base =
      selectedStatuses.length === 0
        ? scopeTasks.filter((tk) => tk.status !== 'archived')
        : scopeTasks.filter((tk) => statusSet.has(tk.status));

    if (projectScope.kind === 'all' && statusProjectFilters.length > 0) {
      const projFilterSet = new Set(statusProjectFilters);
      base = base.filter((tk) => projFilterSet.has(tk.project_id ?? INBOX_PROJECT_KEY));
    }

    if (priorityFilters.length > 0) {
      const pSet = new Set(priorityFilters);
      base = base.filter((tk) => pSet.has(tk.priority));
    }

    if (quickFilters.hasSession) {
      const tasksWithSession = new Set<string>();
      for (const s of state.sessions) {
        for (const tid of sessionBoundTaskIds(s)) {
          if (!isSessionIgnoredForTask(s, tid)) {
            tasksWithSession.add(tid);
          }
        }
      }
      base = base.filter((tk) => tasksWithSession.has(tk.id));
    }

    if (quickFilters.hasSubtasks) {
      const parentIds = new Set(
        state.tasks
          .filter((tk) => tk.parent_task_id && tk.status !== 'archived')
          .map((tk) => tk.parent_task_id as string)
      );
      base = base.filter((tk) => parentIds.has(tk.id));
    }

    if (quickFilters.hasDueDate) {
      base = base.filter((tk) => Boolean(tk.due_at));
    }

    const q = searchText.trim().toLowerCase();
    if (q) {
      const projMap = new Map(state.projects.map((p) => [p.id, p.name.toLowerCase()]));
      base = base.filter((tk) => {
        if (tk.title.toLowerCase().includes(q)) return true;
        if (tk.description.toLowerCase().includes(q)) return true;
        if ((tk.milestones ?? '').toLowerCase().includes(q)) return true;
        if (tk.tags.some((tg) => tg.toLowerCase().includes(q))) return true;
        if (tk.project_id && (projMap.get(tk.project_id) ?? '').includes(q)) return true;
        const ts = state.sessions.filter((s) => isSessionBoundToTask(s, tk.id));
        return ts.some(
          (s) => s.label.toLowerCase().includes(q) || sessionHintForTask(s, tk.id).toLowerCase().includes(q)
        );
      });
    }

    const pRank: Record<string, number> = { p0: 0, p1: 1, p2: 2, p3: 3 };
    const dir = sortDirection === 'asc' ? 1 : -1;
    return [...base].sort((a, b) => {
      switch (sortOption) {
        case 'priority': {
          const d = (pRank[a.priority] ?? 2) - (pRank[b.priority] ?? 2);
          return d !== 0 ? d * dir : b.updated_at.localeCompare(a.updated_at);
        }
        case 'updatedAt':
          return a.updated_at.localeCompare(b.updated_at) * dir;
        case 'createdAt':
          return a.created_at.localeCompare(b.created_at) * dir;
        case 'dueDate': {
          if (a.due_at && b.due_at) return a.due_at.localeCompare(b.due_at) * dir;
          if (a.due_at) return -1;
          if (b.due_at) return 1;
          return (pRank[a.priority] ?? 2) - (pRank[b.priority] ?? 2);
        }
        case 'title':
          return a.title.localeCompare(b.title) * dir;
      }
    });
  }, [
    state,
    scopeTasks,
    projectScope.kind,
    selectedStatuses,
    statusProjectFilters,
    priorityFilters,
    quickFilters,
    searchText,
    sortOption,
    sortDirection,
  ]);

  if (!state) {
    return (
      <div className="flex h-full w-full items-center justify-center bg-[var(--bg-canvas)] text-[13px] text-[var(--text-muted)]">
        Loading Tether…
      </div>
    );
  }

  if (surface === 'popover') {
    return (
      <MotionConfig reducedMotion="user">
        <QuickInboxPopover state={state} />
      </MotionConfig>
    );
  }

  if (surface === 'quickadd') {
    return (
      <MotionConfig reducedMotion="user">
        <QuickAddSurface state={state} />
      </MotionConfig>
    );
  }

  const selectedTask =
    filteredTasks.find((tk) => tk.id === selectedTaskId) ??
    state.tasks.find((tk) => tk.id === selectedTaskId) ??
    (filteredTasks.length > 0 ? filteredTasks[0] : null);

  const renderTaskDetail = (overlay: boolean) => (
    <TaskDetail
      state={state}
      task={selectedTask}
      overlay={overlay}
      onClose={overlay ? () => setBoardDetailOpen(false) : undefined}
      onUpdateTask={(tk) => void tetherBridge.updateTask(tk).then(applyState)}
      onDeleteTask={(id) => void tetherBridge.deleteTask(id).then(applyState)}
      onMarkDone={(id) => void tetherBridge.markTaskDone(id).then(applyState)}
      onReopen={(id) => void tetherBridge.reopenTask(id).then(applyState)}
      onArchive={(id) => void tetherBridge.archiveTask(id).then(applyState)}
      onAddChecklist={(id, txt) => void tetherBridge.addChecklistItem(id, txt).then(applyState)}
      onToggleChecklist={(id, cid) => void tetherBridge.toggleChecklistItem(id, cid).then(applyState)}
      onDeleteChecklist={(id, cid) => void tetherBridge.deleteChecklistItem(id, cid).then(applyState)}
      onAddTag={(id, tg) => void tetherBridge.addTag(id, tg).then(applyState)}
      onRemoveTag={(id, tg) => void tetherBridge.removeTag(id, tg).then(applyState)}
      onAddURL={(id, u) => void tetherBridge.addPostActionURL(id, u).then(applyState)}
      onRemoveURL={(id, u) => void tetherBridge.removePostActionURL(id, u).then(applyState)}
      onSetAutoOpen={(id, ao) => void tetherBridge.setPostActionsAutoOpen(id, ao).then(applyState)}
      onOpenDispatch={(tk) => setDispatchTask(tk)}
      onOpenBindSession={(tk) => setBindSessionTask(tk)}
      onBindWildSession={(s, tid) =>
        void tetherBridge.bindWildSession(s, tid, s.label || undefined).then(applyState)
      }
      onFocusSession={(sid) => {
        cmdJumpTip.notifyButtonJump();
        void tetherBridge.focusSession(sid);
      }}
      onToggleIgnore={(sid, ig, tid) =>
        void tetherBridge.toggleSessionIgnored(sid, ig, tid).then(applyState)
      }
      onUnbindSession={(sid, tid) => void tetherBridge.unbindSession(sid, tid).then(applyState)}
      onRenameSession={(sid, lbl) => void tetherBridge.renameSession(sid, lbl).then(applyState)}
      onOpenURL={(u) => void tetherBridge.openURL(u)}
      onSelectTask={(tid) => setSelectedTaskId(tid)}
      onSetTaskParent={(tid, pid) => void tetherBridge.setTaskParent(tid, pid).then(applyState)}
      onCreateSubtask={(parent, title) =>
        void tetherBridge
          .createTask({
            projectId: parent.project_id ?? null,
            parentTaskId: parent.id,
            title,
            priority: 'p2',
          })
          .then((res) => {
            if (res.state) applyState(res.state);
          })
      }
    />
  );

  return (
    <MotionConfig reducedMotion="user">
      <div
        ref={workspaceRootRef}
        style={
          {
            '--sidebar-w': `${sidebarWidth}px`,
            '--detail-w': `${detailWidth}px`,
          } as React.CSSProperties
        }
        className="relative flex h-full w-full overflow-hidden bg-[var(--bg-canvas)] text-[var(--text-primary)]"
      >
        {/* Left Navigation Rail — Single-Select Projects Hub with Sort & Search */}
        <Sidebar
          state={state}
          navSection={navSection}
          projectScope={projectScope}
          selectedStatuses={selectedStatuses}
          projectSort={projectSort}
          visibleStatuses={sidebarStatuses}
          showZeroCounts={sidebarShowZero}
          onSelectScope={(scope) => {
            setNavSection('tasks');
            setProjectScope(scope);
            setStatusProjectFilters([]);
            setBoardDetailOpen(false);
          }}
          onToggleGlobalStatus={(st) => {
            setNavSection('tasks');
            if (projectScope.kind !== 'all') {
              setProjectScope({ kind: 'all' });
              setStatusProjectFilters([]);
              setSelectedStatuses([st]);
            } else {
              setSelectedStatuses((prev) =>
                prev.includes(st) ? prev.filter((item) => item !== st) : [...prev, st]
              );
            }
            setBoardDetailOpen(false);
          }}
          onChangeProjectSort={setProjectSort}
          onSelectSection={(sec) => {
            if (sec === 'settings') setSettingsTab('general');
            setNavSection(sec);
          }}
          onOpenNewProject={() => {
            setEditingProject(null);
            setShowProjectModal(true);
          }}
          onEditProject={(p) => {
            setEditingProject(p);
            setShowProjectModal(true);
          }}
          onDeleteProject={(p) => {
            void tetherBridge.deleteProject(p.id).then(applyState);
            if (projectScope.kind === 'project' && projectScope.projectId === p.id) {
              setProjectScope({ kind: 'all' });
            }
            setStatusProjectFilters((prev) => prev.filter((id) => id !== p.id));
          }}
          onTogglePin={(p) => void tetherBridge.toggleProjectPin(p.id).then(applyState)}
          onOpenQuickAdd={() => void tetherBridge.openQuickAdd()}
          onChangeLanguage={(l) => void tetherBridge.setLanguage(l).then(applyState)}
          onChangeAppearance={(a) => void tetherBridge.setAppearance(a).then(applyState)}
        />

        {/* Draggable Split Divider: Sidebar <-> Main (direct CSS-var update, zero drag lag) */}
        <SplitResizeHandle
          side="left"
          cssVarName="--sidebar-w"
          containerRef={workspaceRootRef}
          currentWidth={sidebarWidth}
          min={196}
          max={360}
          defaultWidth={244}
          onCommit={setSidebarWidth}
        />

        {/* Main Content Area */}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          {/* Global warning / error banner */}
          <AnimatePresence>
            {(state.ipc_warning_message || state.error_message) && (
              <motion.div
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto' }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.16, ease: EASE_SWIFT }}
                className="overflow-hidden"
              >
                <div className="flex shrink-0 items-center justify-between gap-2 border-b border-amber-500/25 bg-amber-500/10 px-4 py-1.5 text-[12px] text-amber-700 dark:text-amber-300">
                  <div className="flex items-center gap-2 truncate">
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                    <span className="truncate">{state.error_message || state.ipc_warning_message}</span>
                  </div>
                  {state.error_message && (
                    <button
                      type="button"
                      onClick={() => void tetherBridge.clearError().then(applyState)}
                      className="rounded p-0.5 hover:bg-amber-500/20"
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  )}
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          {/* Non-intrusive update available banner */}
          <AnimatePresence>
            {updateCheckResult?.available && updateCheckResult.version && !updateBannerDismissed && (
              <motion.div
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto' }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.16, ease: EASE_SWIFT }}
                className="overflow-hidden"
              >
                <div className="flex shrink-0 items-center justify-between gap-2 border-b border-[var(--accent-border)] bg-[var(--accent-soft)] px-4 py-1.5 text-[12px] text-[var(--text-primary)]">
                  <div className="flex items-center gap-2 truncate">
                    {isInstallingUpdate ? (
                      <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--accent)]" />
                    ) : (
                      <Download className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" />
                    )}
                    <span className="truncate font-medium">
                      {isInstallingUpdate
                        ? updateProgress?.phase === 'restarting'
                          ? t(state.language, 'update.restarting')
                          : updateProgress?.phase === 'installing'
                            ? t(state.language, 'update.installing')
                            : updateProgress?.total && updateProgress.total > 0
                              ? t(state.language, 'update.downloading_pct', {
                                  pct: Math.min(
                                    100,
                                    Math.round(((updateProgress.downloaded ?? 0) / updateProgress.total) * 100)
                                  ),
                                })
                              : t(state.language, 'update.downloading')
                        : t(state.language, 'update.banner_available', {
                            version: updateCheckResult.version,
                          })}
                    </span>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    {!isInstallingUpdate && (
                      <button
                        type="button"
                        onClick={() => void handleInstallUpdate()}
                        className="rounded-lg btn-primary px-2.5 py-0.5 text-[11.5px] font-medium"
                      >
                        {t(state.language, 'update.install_restart')}
                      </button>
                    )}
                    {!isInstallingUpdate && (
                      <button
                        type="button"
                        onClick={() => setUpdateBannerDismissed(true)}
                        className="rounded p-0.5 text-[var(--text-muted)] hover:bg-black/5 dark:hover:bg-white/10"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                </div>
              </motion.div>
            )}
          </AnimatePresence>

          <div className="flex min-h-0 flex-1 overflow-hidden">
            {navSection === 'wildSessions' ? (
              <WildSessionsView
                state={state}
                onRefresh={() => void tetherBridge.refreshWildSessions().then(applyState)}
                onBind={(s, taskId, label) => void tetherBridge.bindWildSession(s, taskId, label).then(applyState)}
                onConvert={(p) => void tetherBridge.convertWildSessionToTodo(p).then(applyState)}
              />
            ) : navSection === 'settings' ? (
              <SettingsView
                state={state}
                initialTab={settingsTab}
                onChangeLanguage={(l) => void tetherBridge.setLanguage(l).then(applyState)}
                onChangeAppearance={(a) => void tetherBridge.setAppearance(a).then(applyState)}
                sidebarStatuses={sidebarStatuses}
                sidebarShowZero={sidebarShowZero}
                onChangeSidebarStatuses={setSidebarStatuses}
                onChangeSidebarShowZero={setSidebarShowZero}
                onUpdateShortcuts={(shortcuts) =>
                  tetherBridge.setShortcuts(shortcuts).then((res) => {
                    if (res.state) applyState(res.state);
                    return res;
                  })
                }
                onResetShortcuts={() =>
                  tetherBridge.resetShortcuts().then((res) => {
                    if (res.state) applyState(res.state);
                    return res;
                  })
                }
                onImportSelectedTargets={(targets, intoProjectId) =>
                  void tetherBridge
                    .importSelectedTargets(targets, !intoProjectId, intoProjectId)
                    .then(applyState)
                }
                onOpenOnboarding={() => setShowOnboarding(true)}
                onUpsertTarget={(tg) => void tetherBridge.upsertTarget(tg).then(applyState)}
                onDeleteTarget={(id) => void tetherBridge.deleteTarget(id).then(applyState)}
                onSetDefaultTarget={(pid, tid) => void tetherBridge.setDefaultTarget(pid, tid).then(applyState)}
                onUpsertRule={(r) => void tetherBridge.upsertRule(r).then(applyState)}
                onDeleteRule={(id) => void tetherBridge.deleteRule(id).then(applyState)}
                onRequestNotificationPermission={() =>
                  void tetherBridge.requestNotificationPermission().then(applyState)
                }
                onCheckPermissions={() => void tetherBridge.checkPermissions().then(applyState)}
                onSendTestNotification={() =>
                  tetherBridge.sendTestNotification().then((res) => {
                    if (res.state) applyState(res.state);
                    return res;
                  })
                }
                onToggleAiNotificationSummary={(enabled) =>
                  void tetherBridge.setAiNotificationSummary(enabled).then(applyState)
                }
                onRefreshHooks={() => void tetherBridge.refreshCodexHooksStatus().then(applyState)}
                onInstallHooks={() => void tetherBridge.installCodexHooks().then(applyState)}
                onRefreshAntigravityHooks={() =>
                  void tetherBridge.refreshAntigravityHooksStatus().then(applyState)
                }
                onInstallAntigravityHooks={() =>
                  void tetherBridge.installAntigravityHooks().then(applyState)
                }
                onInspectRemoteHosts={() =>
                  void tetherBridge.inspectRemoteHosts().then(applyState)
                }
                onInstallRemoteHost={(host) =>
                  void tetherBridge.installRemoteHost(host).then(applyState)
                }
                onReconnectRemoteTunnel={(host) =>
                  void tetherBridge.reconnectRemoteTunnel(host).then(applyState)
                }
                onRemindersRequestAccess={() => void tetherBridge.remindersRequestAccess().then(applyState)}
                onRemindersRefreshLists={() => void tetherBridge.remindersRefreshLists().then(applyState)}
                onRemindersSetMapping={(p) => void tetherBridge.remindersSetMapping(p).then(applyState)}
                onRemindersCreateListAndMap={(pid, name) =>
                  void tetherBridge.remindersCreateListAndMap(pid, name).then(applyState)
                }
                onRemindersRemoveMapping={(pid) => void tetherBridge.remindersRemoveMapping(pid).then(applyState)}
                onRemindersSyncNow={(pid) =>
                  void tetherBridge.remindersSyncNow(pid).then((res) => {
                    if (res.state) applyState(res.state);
                  })
                }
                updateCheckResult={updateCheckResult}
                isCheckingUpdate={isCheckingUpdate}
                isInstallingUpdate={isInstallingUpdate}
                updateProgress={updateProgress}
                onCheckForUpdates={() => void handleCheckForUpdates(false)}
                onInstallUpdate={() => void handleInstallUpdate()}
              />
            ) : (
              <>
                <TaskListBoard
                  state={state}
                  projectScope={projectScope}
                  selectedStatuses={selectedStatuses}
                  statusProjectFilters={statusProjectFilters}
                  tasks={filteredTasks}
                  scopeTasksUnfilteredByStatus={scopeTasks}
                  selectedTaskId={selectedTask?.id ?? null}
                  viewMode={viewMode}
                  sortOption={sortOption}
                  sortDirection={sortDirection}
                  priorityFilters={priorityFilters}
                  quickFilters={quickFilters}
                  searchText={searchText}
                  groupByProject={groupByProject}
                  searchInputRef={searchInputRef}
                  onSelectTask={(id) => {
                    setSelectedTaskId(id);
                    if (viewMode === 'board') {
                      setBoardDetailOpen(true);
                    }
                  }}
                  onToggleStatusFilter={toggleStatusFilter}
                  onClearStatuses={() => setSelectedStatuses([])}
                  onToggleStatusProjectFilter={toggleStatusProjectFilter}
                  onClearStatusProjectFilters={() => setStatusProjectFilters([])}
                  onEnterProject={(pid) => {
                    setProjectScope({ kind: 'project', projectId: pid });
                    setStatusProjectFilters([]);
                    setBoardDetailOpen(false);
                  }}
                  onChangeViewMode={(mode) => {
                    setViewMode(mode);
                    setBoardDetailOpen(false);
                  }}
                  onChangeSort={handleChangeSortOption}
                  onToggleSortDirection={() =>
                    setSortDirection((d) => (d === 'asc' ? 'desc' : 'asc'))
                  }
                  onTogglePriorityFilter={(p) =>
                    setPriorityFilters((prev) =>
                      prev.includes(p) ? prev.filter((item) => item !== p) : [...prev, p]
                    )
                  }
                  onChangeQuickFilters={setQuickFilters}
                  onClearAllFilters={() => {
                    setStatusProjectFilters([]);
                    setPriorityFilters([]);
                    setQuickFilters({ hasSession: false, hasSubtasks: false, hasDueDate: false });
                    setSearchText('');
                  }}
                  onChangeSearch={setSearchText}
                  onToggleGroupByProject={() => setGroupByProject((v) => !v)}
                  onEditProject={(p) => {
                    setEditingProject(p);
                    setShowProjectModal(true);
                  }}
                  onOpenRemindersSettings={() => {
                    setSettingsTab('reminders');
                    setNavSection('settings');
                  }}
                  onSyncProjectReminders={(pid) =>
                    void tetherBridge.remindersSyncNow(pid).then((res) => {
                      if (res.state) applyState(res.state);
                    })
                  }
                  onOpenNewTask={() => setShowNewTask(true)}
                  onQuickMarkDone={(id) => void tetherBridge.markTaskDone(id).then(applyState)}
                  onQuickFocus={(id) => {
                    cmdJumpTip.notifyButtonJump();
                    void tetherBridge.focusPrimarySession(id);
                  }}
                  cmdPressed={cmdPressed}
                  onResetCmdPressed={resetCmdPressed}
                  onCmdJumpUsed={cmdJumpTip.markCmdJumpUsed}
                  onSetTaskParent={(tid, pid) =>
                    void tetherBridge.setTaskParent(tid, pid).then(applyState)
                  }
                  onOpenBindSession={(tk) => setBindSessionTask(tk)}
                  detailSlot={
                    <>
                      {/* Docked Detail Pane in List Mode — rendered atomically with List (zero double-refresh) */}
                      {viewMode === 'list' && (
                        <>
                          <SplitResizeHandle
                            side="right"
                            cssVarName="--detail-w"
                            containerRef={workspaceRootRef}
                            currentWidth={detailWidth}
                            min={320}
                            max={560}
                            defaultWidth={400}
                            onCommit={setDetailWidth}
                          />
                          {renderTaskDetail(false)}
                        </>
                      )}

                      {/* Slide-Over Detail Inspector in Board Mode (zero reflow of Kanban columns) */}
                      <AnimatePresence>
                        {viewMode === 'board' && boardDetailOpen && selectedTask && (
                          <>
                            <motion.div
                              key="board-detail-backdrop"
                              initial={{ opacity: 0 }}
                              animate={{ opacity: 1 }}
                              exit={{ opacity: 0 }}
                              transition={{ duration: 0.16 }}
                              onClick={() => setBoardDetailOpen(false)}
                              className="absolute inset-0 z-20 bg-slate-950/20 backdrop-blur-[1px]"
                            />
                            <motion.div
                              key="board-detail-drawer"
                              initial={{ x: '100%' }}
                              animate={{ x: 0 }}
                              exit={{ x: '100%' }}
                              transition={{ duration: 0.2, ease: EASE_SWIFT }}
                              className="absolute right-0 top-0 bottom-0 z-30 flex h-full"
                            >
                              {renderTaskDetail(true)}
                            </motion.div>
                          </>
                        )}
                      </AnimatePresence>
                    </>
                  }
                />
              </>
            )}
          </div>
        </div>

        {/* Modals */}
        <AnimatePresence>
          {showNewTask && (
            <NewTaskModal
              state={state}
              defaultProjectId={projectScope.kind === 'project' ? projectScope.projectId : null}
              onClose={() => setShowNewTask(false)}
              onCreate={({ title, description, projectId, priority }) => {
                void tetherBridge.createTask({ title, description, projectId, priority }).then((res) => {
                  if (res.state) applyState(res.state);
                  if (res.task) setSelectedTaskId(res.task.id);
                });
              }}
            />
          )}
        </AnimatePresence>

        <AnimatePresence>
          {showProjectModal && (
            <ProjectModal
              state={state}
              editing={editingProject}
              onClose={() => {
                setShowProjectModal(false);
                setEditingProject(null);
              }}
              onSubmit={({ name, colorOrIcon, defaultTargetId }) => {
                if (editingProject) {
                  void tetherBridge
                    .updateProject({
                      ...editingProject,
                      name,
                      color_or_icon: colorOrIcon,
                      default_target_id: defaultTargetId,
                    })
                    .then(applyState);
                } else {
                  void tetherBridge.createProject({ name, colorOrIcon, defaultTargetId }).then(applyState);
                }
              }}
            />
          )}
        </AnimatePresence>

        <AnimatePresence>
          {dispatchTask && (
            <DispatchModal
              state={state}
              task={dispatchTask}
              onClose={() => setDispatchTask(null)}
              onDispatch={(params) => void tetherBridge.dispatchSession(params).then(applyState)}
            />
          )}
        </AnimatePresence>

        <AnimatePresence>
          {bindSessionTask && (
            <BindSessionModal
              state={state}
              task={bindSessionTask}
              onClose={() => setBindSessionTask(null)}
              onRefresh={() => void tetherBridge.refreshWildSessions().then(applyState)}
              onBind={(s, tid, lbl) =>
                void tetherBridge.bindWildSession(s, tid, lbl).then(applyState)
              }
            />
          )}
        </AnimatePresence>

        <AnimatePresence>
          {showOnboarding && (
            <OnboardingModal
              state={state}
              onStateChange={applyState}
              onComplete={() => setShowOnboarding(false)}
            />
          )}
        </AnimatePresence>

        {/* Non-intrusive Cmd+Click discovery toast when user clicks a jump button */}
        <CmdJumpTipToast
          lang={state.language}
          visible={cmdJumpTip.visible}
          suppressed={cmdPressed}
          onDismissOnce={cmdJumpTip.dismissOnce}
          onDismissForever={cmdJumpTip.dismissForever}
          onHoverChange={cmdJumpTip.setHovered}
        />
      </div>
    </MotionConfig>
  );
};
