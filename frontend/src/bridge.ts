import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen as tauriListen } from '@tauri-apps/api/event';
import type {
  AdapterWarning,
  AgentSession,
  AgentType,
  AppAppearance,
  AppLanguage,
  AppStatePayload,
  DiscoveredTarget,
  EnvironmentMode,
  HandoffRule,
  PostActions,
  Project,
  RemindersSyncResult,
  ShortcutConfig,
  ShortcutUpdateResult,
  TaskPriority,
  TodoTask,
  UpdateCheckResult,
  WorkspaceTarget,
} from './types';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
    webkit?: {
      messageHandlers?: {
        tether?: {
          postMessage: (payload: { method: string; params?: Record<string, unknown> }) => Promise<unknown>;
        };
      };
    };
    __tetherOnEvent?: (event: { type: string; payload?: unknown }) => void;
  }
}

export type BridgeEventListener = (event: { type: string; payload?: unknown }) => void;

const listeners = new Set<BridgeEventListener>();

function emitToListeners(event: { type: string; payload?: unknown }): void {
  listeners.forEach((fn) => fn(event));
}

window.__tetherOnEvent = (event) => {
  emitToListeners(event);
};

function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
}

let tauriEventInitStarted = false;
function ensureTauriEventSubscription(): void {
  if (tauriEventInitStarted || !isTauriRuntime()) {
    return;
  }
  tauriEventInitStarted = true;
  void tauriListen<{ type: string; payload?: unknown }>('tether-event', (evt) => {
    if (evt.payload) {
      emitToListeners(evt.payload);
    }
  });
}

export function onBridgeEvent(listener: BridgeEventListener): () => void {
  ensureTauriEventSubscription();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function isNativeBridgeAvailable(): boolean {
  return isTauriRuntime() || Boolean(window.webkit?.messageHandlers?.tether);
}

// Rich mock state for standalone browser preview / visual QA when running outside WKWebView
let mockState: AppStatePayload = createDemoState();

function createDemoState(): AppStatePayload {
  const now = new Date().toISOString();
  const projects: Project[] = [
    {
      id: 'proj-autofusion',
      name: 'Autofusion Viewer',
      color_or_icon: '#6366f1',
      default_target_id: 'target-1',
      pinned: true,
      post_actions: { urls: ['https://github.com/tether/autofusion/pulls'], auto_open: false },
      created_at: now,
      updated_at: now,
    },
    {
      id: 'proj-hyperblaze',
      name: 'HyperBlaze',
      color_or_icon: '#10b981',
      default_target_id: 'target-2',
      pinned: false,
      post_actions: { urls: [], auto_open: false },
      created_at: now,
      updated_at: now,
    },
    {
      id: 'proj-ssh',
      name: 'SSH: gpu-dev-l40s',
      color_or_icon: '#f59e0b',
      default_target_id: 'target-3',
      pinned: false,
      post_actions: { urls: [], auto_open: false },
      created_at: now,
      updated_at: now,
    },
  ];
  const targets: WorkspaceTarget[] = [
    {
      id: 'target-1',
      project_id: 'proj-autofusion',
      label: 'Antigravity · Local',
      agent_type: 'antigravity',
      environment_mode: 'local',
      workspace_path: '/Users/dev/repos/autofusion-viewer',
      created_at: now,
      updated_at: now,
    },
    {
      id: 'target-2',
      project_id: 'proj-hyperblaze',
      label: 'Codex · Local',
      agent_type: 'codex',
      environment_mode: 'local',
      workspace_path: '/Users/dev/repos/hyperblaze',
      created_at: now,
      updated_at: now,
    },
    {
      id: 'target-3',
      project_id: 'proj-ssh',
      label: 'Antigravity · SSH L40S',
      agent_type: 'antigravity',
      environment_mode: 'client_ssh',
      ssh_host: 'gpu-dev-l40s-container',
      workspace_path: '/root/workspace/inference-engine',
      created_at: now,
      updated_at: now,
    },
  ];
  const tasks: TodoTask[] = [
    {
      id: 'task-1',
      project_id: 'proj-autofusion',
      title: 'Fix WebGPU texture streaming memory spike under 4K playback',
      description: 'Investigate command buffer leak when switching camera presets rapidly. Verify VRAM stays below 1.2 GB.',
      milestones: '• Reproduced leak: staging ring buffer retained 2x texture descriptors on preset switch.\n• Patch ready in PR #412, peak VRAM dropped from 2.4 GB to 0.92 GB.',
      milestones_updated_at: now,
      status: 'attention',
      priority: 'p0',
      tags: ['webgpu', 'perf', 'gpu'],
      due_at: now,
      checklist: [
        { id: 'c1', text: 'Reproduce VRAM climb with 4K timeline fixture', done: true },
        { id: 'c2', text: 'Approve staging texture ring-buffer PR', done: false },
      ],
      post_actions: { urls: ['https://github.com/org/autofusion/pull/412'], auto_open: true },
      created_at: now,
      updated_at: now,
    },
    {
      id: 'task-1-sub',
      project_id: 'proj-autofusion',
      parent_task_id: 'task-1',
      title: 'Verify ring buffer eviction under 60fps 4K playback',
      description: 'Compare peak VRAM before and after pool resize.',
      milestones: '',
      status: 'attention',
      priority: 'p2',
      tags: [],
      due_at: null,
      checklist: [],
      post_actions: { urls: [], auto_open: false },
      created_at: now,
      updated_at: now,
    },
    {
      id: 'task-2',
      project_id: 'proj-ssh',
      title: 'Benchmark FP8 KV-cache kernel throughput on L40S cluster',
      description: 'Run nsight profile across batch sizes 8, 16, 32 and summarize latency regression.',
      milestones: '',
      status: 'in_progress',
      priority: 'p1',
      tags: ['cuda', 'ssh', 'fp8'],
      due_at: null,
      checklist: [{ id: 'c3', text: 'Collect p50 / p99 latencies', done: false }],
      post_actions: { urls: [], auto_open: false },
      created_at: now,
      updated_at: now,
    },
    {
      id: 'task-3',
      project_id: 'proj-hyperblaze',
      title: 'Migrate auth token refresh middleware to zero-downtime key rotation',
      description: 'All unit tests and staging integration probes completed cleanly.',
      milestones: '• Dual-key signing & verification window shipped and validated in staging canary.\n• Zero 401 spikes across 3 consecutive key rotations.',
      milestones_updated_at: now,
      status: 'in_review',
      priority: 'p1',
      tags: ['auth', 'backend'],
      due_at: null,
      checklist: [
        { id: 'c4', text: 'Dual-key verification window', done: true },
        { id: 'c5', text: 'Staging canary verification', done: true },
      ],
      post_actions: { urls: ['https://github.com/org/hyperblaze/pull/189'], auto_open: false },
      created_at: now,
      updated_at: now,
    },
    {
      id: 'task-4',
      project_id: null,
      title: 'Draft Q4 agent telemetry & observability spec',
      description: 'Outline trace sampling strategy and latency budgets.',
      milestones: '',
      status: 'backlog',
      priority: 'p2',
      tags: ['rfc'],
      due_at: null,
      checklist: [],
      post_actions: { urls: [], auto_open: false },
      created_at: now,
      updated_at: now,
    },
  ];
  const sessions: AgentSession[] = [
    {
      id: 'sess-1',
      task_id: 'task-1',
      target_id: 'target-1',
      agent_type: 'antigravity',
      external_session_id: 'ag-conv-991a',
      label: 'Profile & Patch Ring Buffer',
      state: 'waiting_input',
      ignored: false,
      extracted_urls: ['https://github.com/org/autofusion/pull/412'],
      last_hint: 'Waiting for confirmation before applying GPU buffer pool resize to production shader pipeline.',
      environment_mode: 'local',
      workspace_path: '/Users/dev/repos/autofusion-viewer',
      last_active_at: now,
      created_at: now,
      updated_at: now,
    },
    {
      id: 'sess-2',
      task_id: 'task-1',
      target_id: 'target-2',
      agent_type: 'codex',
      external_session_id: 'codex-4481',
      label: 'Regression Stress Test',
      state: 'running',
      ignored: false,
      extracted_urls: [],
      last_hint: 'Running 120-second frame-switching soak benchmark…',
      environment_mode: 'local',
      workspace_path: '/Users/dev/repos/autofusion-viewer',
      last_active_at: now,
      created_at: now,
      updated_at: now,
    },
    {
      id: 'sess-3',
      task_id: 'task-2',
      target_id: 'target-3',
      agent_type: 'antigravity',
      external_session_id: 'ag-ssh-7721',
      label: 'L40S Nsight Profile',
      state: 'running',
      ignored: false,
      extracted_urls: [],
      last_hint: 'Profiling batch_size=32 FP8 decode kernel on gpu-dev-l40s-container',
      environment_mode: 'client_ssh',
      ssh_host: 'gpu-dev-l40s-container',
      workspace_path: '/root/workspace/inference-engine',
      last_active_at: now,
      created_at: now,
      updated_at: now,
    },
    {
      id: 'sess-4',
      task_id: 'task-3',
      target_id: 'target-2',
      agent_type: 'codex',
      external_session_id: 'codex-2290',
      label: 'Implement JWKS Rotation',
      state: 'turn_done',
      ignored: false,
      extracted_urls: ['https://github.com/org/hyperblaze/pull/189', 'https://preview.hyperblaze.dev/auth'],
      last_hint: 'Completed JWKS dual-signing middleware and 42/42 integration tests pass.',
      environment_mode: 'local',
      workspace_path: '/Users/dev/repos/hyperblaze',
      last_active_at: now,
      created_at: now,
      updated_at: now,
    },
  ];
  const wild_sessions: AgentSession[] = [
    {
      id: 'wild-1',
      task_id: null,
      target_id: null,
      agent_type: 'antigravity',
      external_session_id: 'ag-wild-882a',
      label: 'Refactor shader compiler cache',
      state: 'running',
      ignored: false,
      extracted_urls: [],
      last_hint: 'Analyzing SPIR-V compilation latency across cold starts…',
      environment_mode: 'client_ssh',
      ssh_host: 'gpu-dev-l40s-container',
      workspace_path: '/root/workspace/autofusion',
      last_active_at: now,
      created_at: now,
      updated_at: now,
    },
    {
      id: 'wild-2',
      task_id: null,
      target_id: null,
      agent_type: 'codex',
      external_session_id: 'codex-wild-119',
      label: 'Fix flaky CI matrix runner',
      state: 'waiting_input',
      ignored: false,
      extracted_urls: [],
      last_hint: 'Permission requested: run git status & docker ps',
      environment_mode: 'local',
      workspace_path: '/Users/dev/repos/hyperblaze',
      last_active_at: now,
      created_at: now,
      updated_at: now,
    },
  ];
  const rules: HandoffRule[] = [
    {
      id: 'rule-1',
      scope: 'global',
      trigger_event: 'on_waiting_input',
      conditions: { dnd_respect: false, only_background: false },
      actions: [{ type: 'notify', mode: 'persistent', sound: true }],
      enabled: true,
      created_at: now,
      updated_at: now,
    },
    {
      id: 'rule-2',
      scope: 'global',
      trigger_event: 'on_all_sessions_done',
      conditions: { dnd_respect: true, only_background: false },
      actions: [
        { type: 'notify', mode: 'banner', sound: true },
        { type: 'open_extracted_url', trigger_mode: 'click_to_open' },
      ],
      enabled: true,
      created_at: now,
      updated_at: now,
    },
  ];

  return {
    counts: { attention: 1, running: 2, in_review: 1 },
    projects,
    targets,
    tasks,
    sessions,
    wild_sessions,
    rules,
    language: 'zh-Hans',
    appearance: 'dark',
    effective_theme: 'dark',
    shortcuts: {
      quick_add: 'Super+Shift+Space',
      show_app: 'Alt+Shift+KeyT',
      new_task: 'Super+KeyN',
      search: 'Super+KeyF',
    },
    selected_task_id: 'task-1',
    codex_hooks_status: {
      installed: true,
      hooks_path: '~/.codex/hooks.json',
      configured_events: ['SessionStart', 'UserPromptSubmit', 'PermissionRequest', 'Stop'],
      missing_events: [],
    },
    antigravity_hooks_status: {
      installed: false,
      hooks_path: '~/.gemini/config/hooks.json',
      configured_events: [],
      missing_events: ['SessionStart', 'PreInvocation', 'Stop'],
      mcp_config_path: '~/.gemini/config/mcp_config.json',
      mcp_installed: false,
    },
    last_import_warnings: [],
    is_refreshing_wild_sessions: false,
    is_importing_targets: false,
    onboarding_completed: true,
    accessibility_trusted: true,
    remote_hosts: [
      {
        host: 'gpu-dev-l40s-container',
        reachable: true,
        remote_home: '/root',
        bridge_installed: false,
        bridge_version: null,
        bridge_up_to_date: false,
        antigravity_hooks_installed: false,
        antigravity_hooks_missing: ['SessionStart', 'PreInvocation', 'Stop'],
        antigravity_mcp_installed: false,
        codex_present: false,
        codex_hooks_installed: false,
        remote_socket_present: false,
        tunnel_state: 'connected',
        tunnel_reconnect_attempts: 0,
        tunnel_last_error: null,
        error_message: null,
      },
    ],
    is_inspecting_remote_hosts: false,
    installing_remote_host: null,
    reminders: {
      auth_status: 'authorized',
      lists: [
        { id: 'rem-list-1', title: 'Autofusion Viewer', color: '#5b7fa6' },
        { id: 'rem-list-2', title: 'HyperBlaze', color: '#4d8b6f' },
        { id: 'rem-list-3', title: 'Personal Inbox', color: '#71717a' },
      ],
      mappings: [
        {
          project_id: 'proj-autofusion',
          reminder_list_id: 'rem-list-1',
          reminder_list_name: 'Autofusion Viewer',
          enabled: true,
          last_synced_at: now,
        },
      ],
      last_sync_result: {
        synced_projects: 1,
        pushed_to_reminders: 1,
        pulled_from_reminders: 0,
        status_synced_to_reminders: 0,
        status_synced_from_reminders: 0,
        errors: [],
        synced_at: now,
      },
      is_syncing: false,
    },
  };
}

async function invoke<T = unknown>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  if (isTauriRuntime()) {
    ensureTauriEventSubscription();
    return await tauriInvoke<T>('tether_rpc', { method, params });
  }

  const handler = window.webkit?.messageHandlers?.tether;
  if (handler) {
    const raw = await handler.postMessage({ method, params });
    if (typeof raw === 'string') {
      return JSON.parse(raw) as T;
    }
    return raw as T;
  }

  // Browser preview mock handler
  switch (method) {
    case 'getState':
      return mockState as unknown as T;
    case 'setLanguage':
      mockState = { ...mockState, language: params.language as AppLanguage };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    case 'setAppearance': {
      const appearance = params.appearance as AppAppearance;
      const effective_theme = appearance === 'light' ? 'light' : 'dark';
      mockState = { ...mockState, appearance, effective_theme };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'setShortcuts': {
      const shortcuts = params.shortcuts as ShortcutConfig;
      mockState = { ...mockState, shortcuts };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return { ok: true, error: null, state: mockState } as unknown as T;
    }
    case 'resetShortcuts': {
      const shortcuts: ShortcutConfig = {
        quick_add: 'Super+Shift+Space',
        show_app: 'Alt+Shift+KeyT',
        new_task: 'Super+KeyN',
        search: 'Super+KeyF',
      };
      mockState = { ...mockState, shortcuts };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return { ok: true, error: null, state: mockState } as unknown as T;
    }
    case 'createTask': {
      const now = new Date().toISOString();
      const id = `task-${Date.now()}`;
      const parentTaskId = (params.parentTaskId as string | null) ?? null;
      const parentTask = parentTaskId
        ? mockState.tasks.find((t) => t.id === parentTaskId)
        : undefined;
      const newTask: TodoTask = {
        id,
        project_id: parentTask ? parentTask.project_id ?? null : (params.projectId as string | null) ?? null,
        parent_task_id: parentTaskId,
        title: String(params.title ?? 'Untitled Task'),
        description: String(params.description ?? ''),
        milestones: String(params.milestones ?? ''),
        milestones_updated_at: params.milestones ? now : null,
        status: 'backlog',
        priority: (params.priority as TaskPriority) ?? 'p2',
        tags: [],
        checklist: [],
        post_actions: { urls: [], auto_open: false },
        created_at: now,
        updated_at: now,
      };
      mockState = {
        ...mockState,
        tasks: [newTask, ...mockState.tasks],
        selected_task_id: parentTaskId ? mockState.selected_task_id : id,
      };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return { task: newTask, state: mockState } as unknown as T;
    }
    case 'setTaskParent': {
      const tid = String(params.taskId ?? '');
      const pid = (params.parentTaskId as string | null) ?? null;
      if (tid && tid !== pid) {
        const parentTask = pid ? mockState.tasks.find((t) => t.id === pid) : undefined;
        mockState = {
          ...mockState,
          tasks: mockState.tasks.map((task) =>
            task.id === tid
              ? {
                  ...task,
                  parent_task_id: pid,
                  project_id: parentTask ? parentTask.project_id ?? null : task.project_id,
                }
              : task
          ),
        };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'markTaskDone':
      mockState = {
        ...mockState,
        tasks: mockState.tasks.map((task) =>
          task.id === params.taskId ? { ...task, status: 'done' } : task
        ),
      };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    case 'remindersRequestAccess':
      if (mockState.reminders) {
        mockState = { ...mockState, reminders: { ...mockState.reminders, auth_status: 'authorized' } };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    case 'remindersSetMapping': {
      if (mockState.reminders) {
        const pid = String(params.projectId);
        const listId = String(params.reminderListId);
        const listName = String(params.reminderListName);
        const enabled = Boolean(params.enabled);
        const conflict = mockState.reminders.mappings.find(
          (m) => m.reminder_list_id === listId && m.project_id !== pid
        );
        if (conflict) {
          const ownerName =
            mockState.projects.find((p) => p.id === conflict.project_id)?.name ?? conflict.project_id;
          mockState = {
            ...mockState,
            error_message: `Reminder list '${listName}' is already linked to project '${ownerName}' (1:1 binding enforced).`,
          };
          listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
          return mockState as unknown as T;
        }
        const others = mockState.reminders.mappings.filter((m) => m.project_id !== pid);
        mockState = {
          ...mockState,
          error_message: null,
          reminders: {
            ...mockState.reminders,
            mappings: [
              ...others,
              {
                project_id: pid,
                reminder_list_id: listId,
                reminder_list_name: listName,
                enabled,
                last_synced_at: new Date().toISOString(),
              },
            ],
          },
        };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'remindersCreateListAndMap': {
      if (mockState.reminders) {
        const pid = String(params.projectId);
        const name = String(params.listName);
        const newList = { id: `rem-list-${Date.now()}`, title: name, color: '#5b7fa6' };
        const others = mockState.reminders.mappings.filter((m) => m.project_id !== pid);
        mockState = {
          ...mockState,
          reminders: {
            ...mockState.reminders,
            lists: [...mockState.reminders.lists, newList],
            mappings: [
              ...others,
              {
                project_id: pid,
                reminder_list_id: newList.id,
                reminder_list_name: newList.title,
                enabled: true,
                last_synced_at: new Date().toISOString(),
              },
            ],
          },
        };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'remindersRemoveMapping': {
      if (mockState.reminders) {
        const pid = String(params.projectId);
        mockState = {
          ...mockState,
          reminders: {
            ...mockState.reminders,
            mappings: mockState.reminders.mappings.filter((m) => m.project_id !== pid),
          },
        };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'remindersSyncNow': {
      const res: RemindersSyncResult = {
        synced_projects: mockState.reminders?.mappings.filter((m) => m.enabled).length ?? 0,
        pushed_to_reminders: 0,
        pulled_from_reminders: 0,
        status_synced_to_reminders: 0,
        status_synced_from_reminders: 0,
        errors: [],
        synced_at: new Date().toISOString(),
      };
      if (mockState.reminders) {
        mockState = {
          ...mockState,
          reminders: { ...mockState.reminders, last_sync_result: res, is_syncing: false },
        };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return { result: res, state: mockState } as unknown as T;
    }
    case 'discoverTargetsPreview': {
      const demoTargets: DiscoveredTarget[] = [
        {
          agent_type: 'antigravity',
          project_name: 'Autofusion Viewer',
          label: 'Antigravity · Local',
          environment_mode: 'local',
          workspace_path: '/Users/dev/repos/autofusion-viewer',
        },
        {
          agent_type: 'codex',
          project_name: 'HyperBlaze',
          label: 'Codex · Local',
          environment_mode: 'local',
          workspace_path: '/Users/dev/repos/hyperblaze',
        },
        {
          agent_type: 'codex',
          project_name: 'inference-engine',
          label: 'Codex · SSH',
          environment_mode: 'client_ssh',
          ssh_host: 'gpu-dev-l40s-container',
          workspace_path: '/root/workspace/inference-engine',
        },
      ];
      return { targets: demoTargets, warnings: [] } as unknown as T;
    }
    case 'importSelectedTargets': {
      const incoming = (params.targets as DiscoveredTarget[] | undefined) ?? [];
      const now = new Date().toISOString();
      const existingNames = new Set(mockState.projects.map((p) => p.name.toLowerCase()));
      const newProjs: Project[] = [];
      for (const dt of incoming) {
        if (!existingNames.has(dt.project_name.toLowerCase())) {
          existingNames.add(dt.project_name.toLowerCase());
          newProjs.push({
            id: `proj-${Date.now()}-${newProjs.length}`,
            name: dt.project_name,
            color_or_icon: '#5b7fa6',
            pinned: false,
            post_actions: { urls: [], auto_open: false },
            created_at: now,
            updated_at: now,
          });
        }
      }
      if (newProjs.length > 0) {
        mockState = { ...mockState, projects: [...mockState.projects, ...newProjs] };
      }
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'setAiNotificationSummary': {
      const enabled = Boolean(params.enabled);
      mockState = { ...mockState, ai_notification_summary: enabled };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    }
    case 'checkPermissions':
      return mockState as unknown as T;
    case 'requestAccessibilityPermission':
      mockState = { ...mockState, accessibility_trusted: true };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    case 'installAntigravityHooks':
      mockState = {
        ...mockState,
        antigravity_hooks_status: {
          installed: true,
          hooks_path: '~/.gemini/config/hooks.json',
          configured_events: ['SessionStart', 'PreInvocation', 'Stop'],
          missing_events: [],
        },
      };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    case 'setOnboardingCompleted':
      mockState = { ...mockState, onboarding_completed: Boolean(params.completed) };
      listeners.forEach((fn) => fn({ type: 'state', payload: mockState }));
      return mockState as unknown as T;
    case 'checkForUpdates':
      return {
        current_version: mockState.app_version ?? '0.1.0',
        available: false,
        version: null,
        date: null,
        body: null,
        error: null,
      } as unknown as T;
    case 'installUpdate':
      return { ok: false, error: 'Updates require running Tether.app' } as unknown as T;
    default:
      return mockState as unknown as T;
  }
}

export const tetherBridge = {
  getState: () => invoke<AppStatePayload>('getState'),
  reload: () => invoke<AppStatePayload>('reload'),
  setLanguage: (language: AppLanguage) => invoke<AppStatePayload>('setLanguage', { language }),
  setAppearance: (appearance: AppAppearance) => invoke<AppStatePayload>('setAppearance', { appearance }),
  setShortcuts: (shortcuts: ShortcutConfig) =>
    invoke<ShortcutUpdateResult>('setShortcuts', { shortcuts }),
  resetShortcuts: () => invoke<ShortcutUpdateResult>('resetShortcuts'),
  clearError: () => invoke<AppStatePayload>('clearError'),

  // Window & Surface controls
  startWindowDrag: () => invoke<void>('startWindowDrag'),
  openMainWindow: () => invoke<void>('openMainWindow'),
  selectTaskAndShow: (taskId: string) => invoke<void>('selectTaskAndShow', { taskId }),
  openQuickAdd: () => invoke<void>('openQuickAdd'),
  closeQuickAdd: () => invoke<void>('closeQuickAdd'),
  quitApp: () => invoke<void>('quitApp'),

  // Projects
  createProject: (params: {
    name: string;
    colorOrIcon: string;
    defaultTargetId?: string | null;
    pinned?: boolean;
  }) => invoke<AppStatePayload>('createProject', params),
  updateProject: (project: Project) => invoke<AppStatePayload>('updateProject', { project }),
  toggleProjectPin: (projectId: string) => invoke<AppStatePayload>('toggleProjectPin', { projectId }),
  deleteProject: (projectId: string) => invoke<AppStatePayload>('deleteProject', { projectId }),

  // Targets
  upsertTarget: (target: {
    id?: string;
    project_id: string;
    label: string;
    agent_type: AgentType;
    environment_mode: EnvironmentMode;
    ssh_host?: string | null;
    workspace_path: string;
  }) => invoke<AppStatePayload>('upsertTarget', { target }),
  deleteTarget: (targetId: string) => invoke<AppStatePayload>('deleteTarget', { targetId }),
  setDefaultTarget: (projectId: string, targetId: string) =>
    invoke<AppStatePayload>('setDefaultTarget', { projectId, targetId }),
  importTargets: (agentType?: AgentType | null) =>
    invoke<AppStatePayload>('importTargets', { agentType: agentType ?? null }),
  discoverTargetsPreview: (agentType?: AgentType | null) =>
    invoke<{ targets: DiscoveredTarget[]; warnings: AdapterWarning[] }>('discoverTargetsPreview', {
      agentType: agentType ?? null,
    }),
  importSelectedTargets: (
    targets: DiscoveredTarget[],
    createProjects = true,
    intoProjectId?: string | null
  ) =>
    invoke<AppStatePayload>('importSelectedTargets', {
      targets,
      createProjects,
      intoProjectId: intoProjectId ?? null,
    }),
  checkPermissions: () => invoke<AppStatePayload>('checkPermissions'),
  requestAccessibilityPermission: () => invoke<AppStatePayload>('requestAccessibilityPermission'),
  setOnboardingCompleted: (completed: boolean) =>
    invoke<AppStatePayload>('setOnboardingCompleted', { completed }),

  // Tasks
  createTask: (params: {
    projectId?: string | null;
    parentTaskId?: string | null;
    title: string;
    description?: string;
    priority?: TaskPriority;
    postActions?: PostActions;
  }) => invoke<{ task?: TodoTask; state: AppStatePayload }>('createTask', params),
  setTaskParent: (taskId: string, parentTaskId: string | null) =>
    invoke<AppStatePayload>('setTaskParent', { taskId, parentTaskId }),
  createQuickAddTask: (params: {
    title: string;
    projectId?: string | null;
    priority: TaskPriority;
    followUpURL?: string | null;
    targetId?: string | null;
    dispatchNow: boolean;
  }) => invoke<{ task?: TodoTask; state: AppStatePayload }>('createQuickAddTask', params),
  updateTask: (task: TodoTask) => invoke<AppStatePayload>('updateTask', { task }),
  deleteTask: (taskId: string) => invoke<AppStatePayload>('deleteTask', { taskId }),
  markTaskDone: (taskId: string) => invoke<AppStatePayload>('markTaskDone', { taskId }),
  reopenTask: (taskId: string) => invoke<AppStatePayload>('reopenTask', { taskId }),
  archiveTask: (taskId: string) => invoke<AppStatePayload>('archiveTask', { taskId }),
  addChecklistItem: (taskId: string, text: string) =>
    invoke<AppStatePayload>('addChecklistItem', { taskId, text }),
  toggleChecklistItem: (taskId: string, itemId: string) =>
    invoke<AppStatePayload>('toggleChecklistItem', { taskId, itemId }),
  deleteChecklistItem: (taskId: string, itemId: string) =>
    invoke<AppStatePayload>('deleteChecklistItem', { taskId, itemId }),
  addTag: (taskId: string, tag: string) => invoke<AppStatePayload>('addTag', { taskId, tag }),
  removeTag: (taskId: string, tag: string) => invoke<AppStatePayload>('removeTag', { taskId, tag }),
  addPostActionURL: (taskId: string, url: string) =>
    invoke<AppStatePayload>('addPostActionURL', { taskId, url }),
  removePostActionURL: (taskId: string, url: string) =>
    invoke<AppStatePayload>('removePostActionURL', { taskId, url }),
  setPostActionsAutoOpen: (taskId: string, autoOpen: boolean) =>
    invoke<AppStatePayload>('setPostActionsAutoOpen', { taskId, autoOpen }),

  // Sessions
  dispatchSession: (params: {
    taskId: string;
    targetId?: string | null;
    prompt?: string | null;
    label?: string | null;
  }) => invoke<AppStatePayload>('dispatchSession', params),
  focusSession: (sessionId: string) => invoke<{ focused: boolean }>('focusSession', { sessionId }),
  focusPrimarySession: (taskId: string) => invoke<void>('focusPrimarySession', { taskId }),
  toggleSessionIgnored: (sessionId: string, ignored: boolean, taskId?: string) =>
    invoke<AppStatePayload>('toggleSessionIgnored', { sessionId, ignored, taskId: taskId ?? null }),
  unbindSession: (sessionId: string, taskId?: string) =>
    invoke<AppStatePayload>('unbindSession', { sessionId, taskId: taskId ?? null }),
  renameSession: (sessionId: string, label: string) =>
    invoke<AppStatePayload>('renameSession', { sessionId, label }),

  // Wild Sessions
  refreshWildSessions: () => invoke<AppStatePayload>('refreshWildSessions'),
  bindWildSession: (session: AgentSession, taskId: string, label?: string) =>
    invoke<AppStatePayload>('bindWildSession', { sessionId: session.id, taskId, label: label ?? null }),
  convertWildSessionToTodo: (params: {
    sessionId: string;
    title: string;
    projectId?: string | null;
    priority: TaskPriority;
  }) => invoke<AppStatePayload>('convertWildSessionToTodo', params),

  // Rules & Hooks & URLs
  upsertRule: (rule: HandoffRule) => invoke<AppStatePayload>('upsertRule', { rule }),
  deleteRule: (ruleId: string) => invoke<AppStatePayload>('deleteRule', { ruleId }),
  requestNotificationPermission: () => invoke<AppStatePayload>('requestNotificationPermission'),
  sendTestNotification: () =>
    invoke<{ ok: boolean; auth_status?: string; error?: string | null; state?: AppStatePayload }>(
      'sendTestNotification'
    ),
  setAiNotificationSummary: (enabled: boolean) =>
    invoke<AppStatePayload>('setAiNotificationSummary', { enabled }),
  refreshCodexHooksStatus: () => invoke<AppStatePayload>('refreshCodexHooksStatus'),
  installCodexHooks: () => invoke<AppStatePayload>('installCodexHooks'),
  refreshAntigravityHooksStatus: () => invoke<AppStatePayload>('refreshAntigravityHooksStatus'),
  installAntigravityHooks: () => invoke<AppStatePayload>('installAntigravityHooks'),
  inspectRemoteHosts: () => invoke<AppStatePayload>('inspectRemoteHosts'),
  installRemoteHost: (host: string) => invoke<AppStatePayload>('installRemoteHost', { host }),
  reconnectRemoteTunnel: (host: string) => invoke<AppStatePayload>('reconnectRemoteTunnel', { host }),
  openURL: (url: string) => invoke<{ opened: boolean }>('openURL', { url }),
  openPrimaryFollowUpURL: (taskId: string) => invoke<void>('openPrimaryFollowUpURL', { taskId }),

  // Apple Reminders Bidirectional Sync
  remindersRequestAccess: () => invoke<AppStatePayload>('remindersRequestAccess'),
  remindersRefreshLists: () => invoke<AppStatePayload>('remindersRefreshLists'),
  remindersSetMapping: (params: {
    projectId: string;
    reminderListId: string;
    reminderListName: string;
    enabled: boolean;
  }) => invoke<AppStatePayload>('remindersSetMapping', params),
  remindersCreateListAndMap: (projectId: string, listName: string) =>
    invoke<AppStatePayload>('remindersCreateListAndMap', { projectId, listName }),
  remindersRemoveMapping: (projectId: string) =>
    invoke<AppStatePayload>('remindersRemoveMapping', { projectId }),
  remindersSyncNow: (projectId?: string | null) =>
    invoke<{ result?: RemindersSyncResult; state: AppStatePayload }>('remindersSyncNow', {
      projectId: projectId ?? null,
    }),

  // In-App Auto-Updater
  checkForUpdates: () => invoke<UpdateCheckResult>('checkForUpdates'),
  installUpdate: () => invoke<{ ok: boolean; error?: string | null }>('installUpdate'),
};
