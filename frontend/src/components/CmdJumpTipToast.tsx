import React from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { ArrowUpRight, X } from 'lucide-react';
import type { AppLanguage } from '../types';
import { t } from '../i18n';
import { EASE_SWIFT, SPRING_PILL } from '../motion';
import { modKeyLabel } from '../utils/platform';

interface CmdJumpTipToastProps {
  lang: AppLanguage;
  visible: boolean;
  suppressed?: boolean;
  compact?: boolean;
  onDismissOnce: () => void;
  onDismissForever: () => void;
  onHoverChange?: (hovered: boolean) => void;
}

export const CmdJumpTipToast: React.FC<CmdJumpTipToastProps> = ({
  lang,
  visible,
  suppressed = false,
  compact = false,
  onDismissOnce,
  onDismissForever,
  onHoverChange,
}) => {
  const show = visible && !suppressed;
  const prefix = t(lang, 'toast.cmd_jump_tip_prefix');
  const suffix = t(lang, 'toast.cmd_jump_tip_suffix');

  return (
    <AnimatePresence>
      {show && (
        <motion.div
          key="cmd-jump-discovery-toast"
          initial={{ opacity: 0, y: 14, scale: 0.96 }}
          animate={{ opacity: 1, y: 0, scale: 1, transition: SPRING_PILL }}
          exit={{ opacity: 0, y: 8, scale: 0.97, transition: { duration: 0.16, ease: EASE_SWIFT } }}
          onMouseEnter={() => onHoverChange?.(true)}
          onMouseLeave={() => onHoverChange?.(false)}
          role="status"
          aria-live="polite"
          className={`pointer-events-auto fixed z-50 ${
            compact
              ? 'inset-x-3 bottom-12'
              : 'bottom-4 left-1/2 -translate-x-1/2 max-w-[calc(100vw-32px)]'
          }`}
        >
          <div
            className={`flex items-center gap-2.5 rounded-xl border border-[var(--accent-border)] bg-[var(--bg-surface)]/96 text-[var(--text-primary)] shadow-[0_12px_32px_-8px_rgba(15,23,42,0.22),0_0_0_0.5px_var(--accent-border)] backdrop-blur-md dark:shadow-[0_14px_36px_-8px_rgba(0,0,0,0.6),0_0_0_0.5px_var(--accent-border)] ${
              compact ? 'flex-wrap px-3 py-2 text-[11.5px]' : 'px-3.5 py-2 text-[12px]'
            }`}
          >
            <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-md bg-[var(--accent-soft)] text-[var(--accent-fg)]">
              <ArrowUpRight className="h-3.5 w-3.5" />
            </span>

            <span className="min-w-0 flex-1 leading-snug text-[var(--text-secondary)]">
              <span>{prefix}</span>
              <kbd className="mx-1 inline-flex h-[18px] min-w-[20px] items-center justify-center rounded border border-[var(--accent-border)] bg-[var(--accent-soft)] px-1 font-sans text-[11px] font-semibold leading-none text-[var(--accent-fg)] shadow-[0_1px_0_rgba(37,99,235,0.16)]">
                {modKeyLabel()}
              </kbd>
              <span>{suffix}</span>
            </span>

            <div className="flex shrink-0 items-center gap-1 border-l border-[var(--border-subtle)] pl-2">
              <button
                type="button"
                onClick={onDismissForever}
                className="rounded-md px-1.5 py-0.5 text-[11px] font-medium text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                {t(lang, 'toast.dont_show_again')}
              </button>
              <button
                type="button"
                onClick={onDismissOnce}
                aria-label={t(lang, 'toast.close')}
                className="flex h-5 w-5 items-center justify-center rounded-md text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
};
