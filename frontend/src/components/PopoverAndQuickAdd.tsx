import React, { useEffect, useRef, useState } from 'react';
import {
  ArrowUpRight,
  Check,
  CheckCircle2,
  ExternalLink,
  Link2,
  Plus,
  Power,
  Send,
  Sparkles,
  X,
} from 'lucide-react';
import type { AppStatePayload, TaskPriority } from '../types';
import { isSessionBoundToTask, isSessionIgnoredForTask, sessionStateForTask } from '../types';
import { t } from '../i18n';
import { PriorityBadge, StatusBadge, TetherLogo } from './Badges';
import { CmdJumpTipToast } from './CmdJumpTipToast';
import { tetherBridge } from '../bridge';
import { useCmdPressed } from '../hooks/useCmdPressed';
import { useCmdJumpTip } from '../hooks/useCmdJumpTip';
import { isImeComposingEvent } from '../utils/ime';
import { isPrimaryModEvent } from '../utils/platform';

export const QuickInboxPopover: React.FC<{ state: AppStatePayload }> = ({ state }) => {
  const lang = state.language;
  const [cmdPressed, resetCmdPressed] = useCmdPressed();
  const cmdJumpTip = useCmdJumpTip();
  const actionable = state.tasks
    .filter((tk) => tk.status === 'attention' || tk.status === 'in_review')
    .sort((a, b) => {
      if (a.status !== b.status) return a.status === 'attention' ? -1 : 1;
      return a.priority.localeCompare(b.priority);
    });

  return (
    <div className="flex h-full w-full flex-col bg-[var(--bg-canvas)] text-[var(--text-primary)]">
      {/* Top brand + stat bar */}
      <div className="border-b border-[var(--border-subtle)] bg-[var(--bg-rail)] px-3.5 py-3">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <TetherLogo size={18} />
            <span className="text-[13.5px] font-semibold tracking-tight">Tether</span>
          </div>
          <button
            type="button"
            onClick={() => void tetherBridge.openQuickAdd()}
            className="inline-flex items-center gap-1 rounded-lg btn-primary px-2.5 py-1 text-[11.5px] font-medium"
          >
            <Plus className="h-3 w-3" />
            {t(lang, 'nav.quick_add')}
          </button>
        </div>

        <div className="mt-2.5 grid grid-cols-3 gap-1.5">
          <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-center">
            <div className="text-[14px] font-bold tabular-nums text-amber-600 dark:text-amber-400">
              {state.counts.attention}
            </div>
            <div className="text-[10px] font-medium text-[var(--text-muted)]">{t(lang, 'popover.attention')}</div>
          </div>
          <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-center">
            <div className="text-[14px] font-bold tabular-nums text-blue-600 dark:text-blue-400">
              {state.counts.running}
            </div>
            <div className="text-[10px] font-medium text-[var(--text-muted)]">{t(lang, 'popover.running')}</div>
          </div>
          <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-center">
            <div className="text-[14px] font-bold tabular-nums text-emerald-600 dark:text-emerald-400">
              {state.counts.in_review}
            </div>
            <div className="text-[10px] font-medium text-[var(--text-muted)]">{t(lang, 'popover.in_review')}</div>
          </div>
        </div>
      </div>

      {/* Actionable List */}
      <div className="flex-1 overflow-y-auto p-3 space-y-2">
        {actionable.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center text-center py-8">
            <CheckCircle2 className="mb-2 h-7 w-7 text-emerald-500/70" />
            <div className="text-[13.5px] font-semibold">{t(lang, 'empty.popover.title')}</div>
            <p className="mt-0.5 max-w-[240px] text-[12px] text-[var(--text-muted)]">
              {t(lang, 'empty.popover.subtitle')}
            </p>
          </div>
        ) : (
          actionable.map((task) => {
            const taskSessions = state.sessions.filter(
              (s) => isSessionBoundToTask(s, task.id) && !isSessionIgnoredForTask(s, task.id)
            );
            const primarySession =
              taskSessions.find((s) => {
                const st = sessionStateForTask(s, task.id);
                return st === 'waiting_input' || st === 'failed';
              }) ??
              taskSessions.find((s) => sessionStateForTask(s, task.id) === 'running') ??
              taskSessions.find((s) => sessionStateForTask(s, task.id) === 'blocked') ??
              taskSessions[0];
            const primarySessionName = primarySession
              ? (primarySession.label?.trim() || primarySession.external_session_id || '').trim()
              : '';
            const cmdJumpReady = cmdPressed && Boolean(primarySession);
            const hasUrl =
              task.post_actions.urls.length > 0 || taskSessions.some((s) => s.extracted_urls.length > 0);
            return (
              <div
                key={task.id}
                onMouseDown={(e) => {
                  if (isPrimaryModEvent(e, state.platform) && e.button === 0 && primarySession) {
                    e.preventDefault();
                  }
                }}
                onClick={(e) => {
                  if (isPrimaryModEvent(e, state.platform) && e.button === 0 && primarySession) {
                    e.preventDefault();
                    e.stopPropagation();
                    resetCmdPressed();
                    cmdJumpTip.markCmdJumpUsed();
                    void tetherBridge.focusSession(primarySession.id);
                    return;
                  }
                  void tetherBridge.selectTaskAndShow(task.id);
                }}
                className={`cmd-card-transition group cursor-pointer rounded-xl border p-3 ${
                  cmdJumpReady
                    ? 'cmd-jump-card'
                    : 'border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]'
                } ${cmdPressed && !primarySession ? 'opacity-40' : ''}`}
              >
                <div className="flex items-center justify-between gap-2">
                  <StatusBadge lang={lang} status={task.status} compact />
                  <div className="relative -my-0.5 grid overflow-hidden py-0.5">
                    <div
                      data-cmd-active={cmdJumpReady ? 'true' : 'false'}
                      aria-hidden={cmdJumpReady || undefined}
                      className="cmd-slot-layer cmd-slot-normal col-start-1 row-start-1 flex items-center justify-end"
                    >
                      <PriorityBadge lang={lang} priority={task.priority} />
                    </div>
                    {primarySession && (
                      <div
                        data-cmd-active={cmdJumpReady ? 'true' : 'false'}
                        aria-hidden={!cmdJumpReady || undefined}
                        className="cmd-slot-layer cmd-slot-jump pointer-events-none col-start-1 row-start-1 flex items-center justify-end"
                      >
                        <span className="inline-flex items-center gap-1 rounded-md border border-[var(--accent-border)] bg-[var(--accent-soft)] px-1.5 py-0.5 text-[10.5px] font-semibold text-[var(--accent-fg)] transition-colors duration-150 group-hover:border-[var(--accent)] group-hover:bg-[var(--accent)] group-hover:text-white">
                          <ExternalLink className="h-2.5 w-2.5" />
                          {t(lang, 'detail.cmd_jump_pill')}
                        </span>
                      </div>
                    )}
                  </div>
                </div>
                <div className="relative mt-1.5 grid overflow-hidden">
                  <div
                    data-cmd-active={cmdJumpReady ? 'true' : 'false'}
                    aria-hidden={cmdJumpReady || undefined}
                    className="cmd-slot-layer cmd-slot-normal col-start-1 row-start-1 line-clamp-2 text-[13px] font-semibold leading-snug"
                  >
                    {task.title}
                  </div>
                  {primarySession && (
                    <div
                      data-cmd-active={cmdJumpReady ? 'true' : 'false'}
                      aria-hidden={!cmdJumpReady || undefined}
                      className="cmd-slot-layer cmd-slot-jump pointer-events-none col-start-1 row-start-1 flex items-center gap-1 self-center text-[13px] font-semibold leading-snug text-[var(--accent-fg)]"
                    >
                      <ArrowUpRight className="h-3.5 w-3.5 shrink-0 transition-transform duration-200 ease-out group-hover:translate-x-[1px] group-hover:-translate-y-[1px]" />
                      <span className="min-w-0 truncate">{primarySessionName}</span>
                    </div>
                  )}
                </div>
                <div
                  className={`mt-2.5 flex items-center gap-1.5 transition-opacity duration-200 ${
                    cmdJumpReady ? 'pointer-events-none opacity-45' : ''
                  }`}
                >
                  {taskSessions.length > 0 && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        cmdJumpTip.notifyButtonJump();
                        void tetherBridge.focusPrimarySession(task.id);
                      }}
                      title={t(lang, 'detail.focus_with_cmd_hint')}
                      className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 py-1 text-[11px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)]"
                    >
                      <ExternalLink className="h-3 w-3" />
                      {t(lang, 'detail.focus')}
                    </button>
                  )}
                  {hasUrl && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void tetherBridge.openPrimaryFollowUpURL(task.id);
                      }}
                      className="inline-flex items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2 py-1 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                    >
                      <Link2 className="h-3 w-3" />
                      {t(lang, 'detail.open')}
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      void tetherBridge.markTaskDone(task.id);
                    }}
                    className="ml-auto inline-flex items-center gap-1 rounded-lg bg-emerald-500/15 px-2 py-1 text-[11px] font-medium text-emerald-600 hover:bg-emerald-500/25 dark:text-emerald-400"
                  >
                    <Check className="h-3 w-3" />
                    {t(lang, 'detail.mark_done')}
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>

      {/* Footer */}
      <div className="flex items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-rail)] px-3.5 py-2.5">
        <button
          type="button"
          onClick={() => void tetherBridge.openMainWindow()}
          className="inline-flex items-center gap-1.5 text-[12px] font-medium text-[var(--text-primary)] hover:text-[var(--text-primary)]"
        >
          <ArrowUpRight className="h-3.5 w-3.5" />
          {t(lang, 'popover.open_main')}
        </button>
        <button
          type="button"
          onClick={() => void tetherBridge.quitApp()}
          className="inline-flex items-center gap-1 text-[11.5px] text-[var(--text-muted)] hover:text-rose-500"
        >
          <Power className="h-3 w-3" />
          {t(lang, 'popover.quit')}
        </button>
      </div>

      <CmdJumpTipToast
        lang={lang}
        visible={cmdJumpTip.visible}
        suppressed={cmdPressed}
        compact
        onDismissOnce={cmdJumpTip.dismissOnce}
        onDismissForever={cmdJumpTip.dismissForever}
        onHoverChange={cmdJumpTip.setHovered}
      />
    </div>
  );
};

export const QuickAddSurface: React.FC<{ state: AppStatePayload }> = ({ state }) => {
  const lang = state.language;
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [title, setTitle] = useState('');
  const [projectId, setProjectId] = useState('');
  const [priority, setPriority] = useState<TaskPriority>('p2');
  const [followUpUrl, setFollowUpUrl] = useState('');
  const [targetId, setTargetId] = useState('');
  const [submitting, setSubmitting] = useState(false);

  const availableTargets = projectId
    ? state.targets.filter((tg) => tg.project_id === projectId)
    : state.targets;

  useEffect(() => {
    inputRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      if (e.key === 'Escape') {
        void tetherBridge.closeQuickAdd();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const submit = async (dispatchNow: boolean) => {
    if (!title.trim() || submitting) return;
    setSubmitting(true);
    try {
      await tetherBridge.createQuickAddTask({
        title: title.trim(),
        projectId: projectId || null,
        priority,
        followUpURL: followUpUrl.trim() || null,
        targetId: targetId || null,
        dispatchNow,
      });
      setTitle('');
      setFollowUpUrl('');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="flex h-full w-full flex-col justify-between bg-[var(--bg-surface)] p-4 text-[var(--text-primary)]">
      <div>
        <div
          onMouseDown={(e) => {
            if ((e.target as HTMLElement).closest('button')) return;
            void tetherBridge.startWindowDrag();
          }}
          className="flex items-center justify-between pb-3"
        >
          <div className="flex items-center gap-2">
            <Sparkles className="h-4 w-4 text-[var(--text-primary)]" />
            <span className="text-[13.5px] font-semibold">{t(lang, 'quickadd.title')}</span>
          </div>
          <button
            type="button"
            onClick={() => void tetherBridge.closeQuickAdd()}
            className="rounded-lg p-1 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <input
          ref={inputRef}
          type="text"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => {
            if (isImeComposingEvent(e)) return;
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              void submit(true);
            } else if (e.key === 'Enter') {
              e.preventDefault();
              void submit(false);
            }
          }}
          placeholder={t(lang, 'quickadd.placeholder')}
          className="h-11 w-full rounded-xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] px-3.5 text-[14.5px] font-medium text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
        />

        <div className="mt-3 grid grid-cols-2 gap-2.5">
          <select
            value={projectId}
            onChange={(e) => {
              setProjectId(e.target.value);
              setTargetId('');
            }}
            className="h-9 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12.5px]"
          >
            <option value="">{t(lang, 'nav.inbox')}</option>
            {state.projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>

          <div className="grid grid-cols-4 gap-1">
            {(['p0', 'p1', 'p2', 'p3'] as TaskPriority[]).map((p) => (
              <button
                key={p}
                type="button"
                onClick={() => setPriority(p)}
                className={`rounded-lg border text-[11.5px] font-semibold uppercase transition ${
                  priority === p
                    ? 'border-[var(--border-strong)] bg-[var(--bg-active)] text-[var(--text-primary)]'
                    : 'border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-secondary)]'
                }`}
              >
                {p}
              </button>
            ))}
          </div>
        </div>

        <div className="mt-2.5 grid grid-cols-2 gap-2.5">
          <input
            type="url"
            value={followUpUrl}
            onChange={(e) => setFollowUpUrl(e.target.value)}
            placeholder={t(lang, 'quickadd.url_placeholder')}
            className="h-9 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--border-strong)] focus:outline-none"
          />
          <select
            value={targetId}
            onChange={(e) => setTargetId(e.target.value)}
            className="h-9 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 text-[12px]"
          >
            <option value="">{t(lang, 'dispatch.target')}</option>
            {availableTargets.map((tg) => (
              <option key={tg.id} value={tg.id}>
                {tg.label} ({tg.agent_type})
              </option>
            ))}
          </select>
        </div>

        {state.error_message && (
          <div className="mt-2.5 rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-1.5 text-[11.5px] text-rose-500">
            {state.error_message}
          </div>
        )}
      </div>

      <div className="flex items-center justify-between border-t border-[var(--border-subtle)] pt-3">
        <span className="text-[11px] text-[var(--text-muted)]">{t(lang, 'quickadd.hint')}</span>
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={!title.trim() || submitting}
            onClick={() => void submit(false)}
            className="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--text-primary)] hover:border-[var(--border-strong)] disabled:opacity-40"
          >
            {t(lang, 'quickadd.create')}
          </button>
          <button
            type="button"
            disabled={!title.trim() || submitting}
            onClick={() => void submit(true)}
            className="inline-flex items-center gap-1.5 rounded-xl btn-primary px-3.5 py-1.5 text-[12.5px] font-medium"
          >
            <Send className="h-3.5 w-3.5" />
            {t(lang, 'quickadd.create_dispatch')}
          </button>
        </div>
      </div>
    </div>
  );
};
