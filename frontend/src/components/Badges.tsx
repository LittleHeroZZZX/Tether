import React from 'react';
import {
  Circle,
  Cpu,
  Globe,
  Laptop,
  Server,
  Sparkles,
  Terminal,
} from 'lucide-react';
import type { AgentType, AppLanguage, EnvironmentMode, SessionState, TaskPriority, TaskStatus } from '../types';
import { sessionStateLabel, statusLabel, t } from '../i18n';

// Tasteful muted editorial swatches (no neon Tailwind rainbow)
export const PROJECT_COLORS = [
  '#71717a',
  '#5b7fa6',
  '#4d8b6f',
  '#c99738',
  '#d97757',
  '#b85d6b',
  '#8b7396',
  '#5a8f8f',
];

export function resolveProjectColor(raw?: string | null): string {
  if (!raw) return '#71717a';
  // Remap legacy neon indigo/purple defaults to calm steel/stone
  const lower = raw.toLowerCase();
  if (lower === '#6366f1' || lower === '#4f46e5' || lower === 'folder' || lower === 'indigo') {
    return '#5b7fa6';
  }
  if (raw.startsWith('#') && (raw.length === 4 || raw.length === 7)) return raw;
  const map: Record<string, string> = {
    blue: '#5b7fa6',
    purple: '#8b7396',
    pink: '#b85d6b',
    red: '#c25450',
    orange: '#d97757',
    amber: '#c99738',
    green: '#4d8b6f',
    teal: '#5a8f8f',
    cyan: '#5b7fa6',
  };
  return map[lower] ?? '#71717a';
}

// Crisp Cobalt-accented Tether brand mark
export const TetherLogo: React.FC<{ size?: number }> = ({ size = 19 }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" className="shrink-0">
    <rect width="24" height="24" rx="6" className="fill-[#2563eb] dark:fill-[#3b82f6]" />
    <path
      d="M7.5 8.5H16.5M12 8.5V16M8.75 15.25C8.75 14.15 9.65 13.25 10.75 13.25H13.25C14.35 13.25 15.25 14.15 15.25 15.25"
      className="stroke-white"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
    <circle cx="8.75" cy="16" r="1.25" className="fill-[#bfdbfe]" />
    <circle cx="15.25" cy="16" r="1.25" className="fill-[#bfdbfe]" />
  </svg>
);

export const StatusDot: React.FC<{ status: TaskStatus; pulse?: boolean }> = ({ status, pulse }) => {
  const colorMap: Record<TaskStatus, string> = {
    attention: 'bg-amber-500',
    in_progress: 'bg-blue-600 dark:bg-blue-400',
    blocked: 'bg-violet-500 dark:bg-violet-400',
    in_review: 'bg-emerald-500',
    backlog: 'bg-slate-400 dark:bg-slate-500',
    done: 'bg-emerald-600/60 dark:bg-emerald-400/60',
    archived: 'bg-slate-400/50',
  };
  const showPulse = pulse ?? status === 'in_progress';
  return (
    <span className="relative inline-flex h-[7px] w-[7px] shrink-0 items-center justify-center">
      {showPulse && (
        <span className={`animate-pulse-ring absolute inline-flex h-full w-full rounded-full ${colorMap[status]}`} />
      )}
      <span className={`relative inline-flex h-[7px] w-[7px] rounded-full ${colorMap[status]}`} />
    </span>
  );
};

// High-clarity semantic status pill with refined tint
export const StatusBadge: React.FC<{ lang: AppLanguage; status: TaskStatus; compact?: boolean }> = ({
  lang,
  status,
  compact,
}) => {
  const textTone: Record<TaskStatus, string> = {
    attention: 'text-amber-700 dark:text-amber-300 border-amber-500/35 bg-amber-500/[0.12]',
    in_progress: 'text-blue-700 dark:text-blue-300 border-blue-500/35 bg-blue-500/[0.11]',
    blocked: 'text-violet-700 dark:text-violet-300 border-violet-500/35 bg-violet-500/[0.11]',
    in_review: 'text-emerald-700 dark:text-emerald-300 border-emerald-500/30 bg-emerald-500/[0.11]',
    backlog: 'text-[var(--text-secondary)] border-[var(--border-subtle)] bg-[var(--bg-elevated)]',
    done: 'text-emerald-700/80 dark:text-emerald-400/85 border-emerald-500/20 bg-emerald-500/[0.06]',
    archived: 'text-[var(--text-muted)] border-[var(--border-subtle)] bg-transparent',
  };

  return (
    <span
      className={`inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border font-medium ${textTone[status]} ${
        compact ? 'px-1.5 py-0.5 text-[11px]' : 'px-2 py-0.5 text-[11.5px]'
      }`}
    >
      <StatusDot status={status} pulse={status === 'in_progress'} />
      <span>{statusLabel(lang, status)}</span>
    </span>
  );
};

export const PriorityBadge: React.FC<{ lang: AppLanguage; priority: TaskPriority }> = ({ lang, priority }) => {
  const styles: Record<TaskPriority, string> = {
    p0: 'border-rose-500/35 bg-rose-500/[0.12] text-rose-700 dark:text-rose-300',
    p1: 'border-amber-500/35 bg-amber-500/[0.11] text-amber-700 dark:text-amber-300',
    p2: 'border-blue-500/20 bg-blue-500/[0.07] text-blue-700 dark:text-blue-300',
    p3: 'border-[var(--border-subtle)] bg-transparent text-[var(--text-muted)]',
  };
  return (
    <span
      className={`inline-flex shrink-0 items-center whitespace-nowrap rounded border px-1.5 py-[1px] font-mono text-[10px] font-semibold tracking-tight tabular-nums ${styles[priority]}`}
    >
      {t(lang, `priority.short.${priority}`)}
    </span>
  );
};

export const SessionStateBadge: React.FC<{ lang: AppLanguage; state: SessionState }> = ({ lang, state }) => {
  const dotMap: Record<SessionState, string> = {
    queued: 'bg-slate-400',
    running: 'bg-blue-600 dark:bg-blue-400',
    waiting_input: 'bg-amber-500',
    blocked: 'bg-violet-500 dark:bg-violet-400',
    turn_done: 'bg-emerald-500',
    failed: 'bg-rose-500',
    closed: 'bg-slate-500',
  };
  const pillMap: Record<SessionState, string> = {
    queued: 'border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)]',
    running: 'border-blue-500/30 bg-blue-500/[0.10] text-blue-700 dark:text-blue-300',
    waiting_input: 'border-amber-500/35 bg-amber-500/[0.12] text-amber-700 dark:text-amber-300',
    blocked: 'border-violet-500/35 bg-violet-500/[0.11] text-violet-700 dark:text-violet-300',
    turn_done: 'border-emerald-500/30 bg-emerald-500/[0.10] text-emerald-700 dark:text-emerald-300',
    failed: 'border-rose-500/35 bg-rose-500/[0.12] text-rose-700 dark:text-rose-300',
    closed: 'border-[var(--border-subtle)] bg-transparent text-[var(--text-muted)]',
  };
  return (
    <span
      className={`inline-flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border px-2 py-0.5 text-[11px] font-medium ${pillMap[state]}`}
    >
      <span className="relative inline-flex h-[6px] w-[6px] shrink-0 items-center justify-center">
        {state === 'running' && (
          <span className={`animate-pulse-ring absolute inline-flex h-full w-full rounded-full ${dotMap[state]}`} />
        )}
        <span className={`relative inline-flex h-[6px] w-[6px] rounded-full ${dotMap[state]}`} />
      </span>
      <span>{sessionStateLabel(lang, state)}</span>
    </span>
  );
};

// Restrained neutral monochrome agent chips
export const AgentBadge: React.FC<{ agent: AgentType }> = ({ agent }) => (
  <span className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[11px] font-medium text-[var(--text-primary)]">
    {agent === 'antigravity' ? (
      <Sparkles className="h-3 w-3 text-[var(--text-secondary)]" />
    ) : (
      <Terminal className="h-3 w-3 text-[var(--text-secondary)]" />
    )}
    {agent === 'antigravity' ? 'Antigravity' : 'Codex'}
  </span>
);

export const EnvBadge: React.FC<{ mode?: EnvironmentMode | null; sshHost?: string | null }> = ({ mode, sshHost }) => {
  if (mode === 'client_ssh' || sshHost) {
    return (
      <span className="inline-flex max-w-[160px] items-center gap-1 truncate rounded-md border border-[var(--border-subtle)] bg-transparent px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-secondary)]">
        <Server className="h-2.5 w-2.5 shrink-0 text-[var(--text-muted)]" />
        <span className="truncate">{sshHost || 'SSH'}</span>
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-transparent px-1.5 py-0.5 text-[10.5px] text-[var(--text-muted)]">
      <Laptop className="h-2.5 w-2.5 shrink-0" />
      Local
    </span>
  );
};

export function projectMonogram(name: string): string {
  const cleaned = name.replace(/^SSH:\s*/i, '').trim();
  if (!cleaned) return 'P';
  const parts = cleaned.split(/[\s\-_/:]+/).filter(Boolean);
  if (parts.length >= 2 && /^[A-Za-z0-9]/.test(parts[0]) && /^[A-Za-z0-9]/.test(parts[1])) {
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }
  return Array.from(cleaned).slice(0, 1).join('').toUpperCase();
}

export const ProjectBadgeIcon: React.FC<{
  name: string;
  colorOrIcon?: string | null;
  size?: 'sm' | 'md';
}> = ({ name, colorOrIcon, size = 'md' }) => {
  const color = resolveProjectColor(colorOrIcon);
  const dim = size === 'sm' ? 'h-5 w-5 text-[10px] rounded-[5px]' : 'h-6 w-6 text-[10.5px] rounded-[6px]';
  return (
    <span
      className={`inline-flex shrink-0 items-center justify-center font-semibold tracking-tight ${dim}`}
      style={{
        backgroundColor: `${color}1f`,
        color,
        border: `1px solid ${color}38`,
      }}
    >
      {projectMonogram(name)}
    </span>
  );
};

export const EmptyIconCircle: React.FC<{ icon: React.ReactNode }> = ({ icon }) => (
  <div className="mb-3 flex h-11 w-11 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-muted)]">
    {icon}
  </div>
);

// Filter out raw internal protobuf enum constants (e.g. EXECUTOR_TERMINATION_REASON_NO_TOOL_CALL)
export function cleanDisplayHint(raw?: string | null): string {
  const trimmed = (raw ?? '').trim();
  if (!trimmed) return '';
  if (/^[A-Z0-9]+(?:_[A-Z0-9]+)+$/.test(trimmed)) return '';
  return trimmed;
}

export { Circle, Cpu, Globe };
