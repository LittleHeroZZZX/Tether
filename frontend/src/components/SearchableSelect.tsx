import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { AnimatePresence, motion } from 'framer-motion';
import { Check, ChevronDown, Plus, Search, Sparkles, X } from 'lucide-react';
import { isImeComposingEvent } from '../utils/ime';
import { EASE_SWIFT } from '../motion';

export interface SearchableOption {
  value: string;
  label: string;
  sublabel?: string;
  dotColor?: string;
  badge?: string;
  recommended?: boolean;
  disabled?: boolean;
  keywords?: string;
}

interface SearchableSelectProps {
  value: string;
  options: SearchableOption[];
  placeholder: string;
  searchPlaceholder?: string;
  emptyText?: string;
  allowClear?: boolean;
  clearLabel?: string;
  disabled?: boolean;
  size?: 'sm' | 'md';
  createActionLabel?: (query: string) => string;
  onCreateFromQuery?: (query: string) => void;
  onChange: (value: string) => void;
  className?: string;
}

export const SearchableSelect: React.FC<SearchableSelectProps> = ({
  value,
  options,
  placeholder,
  searchPlaceholder = 'Search…',
  emptyText = 'No matches',
  allowClear = false,
  clearLabel = 'Clear selection',
  disabled = false,
  size = 'sm',
  createActionLabel,
  onCreateFromQuery,
  onChange,
  className = '',
}) => {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [highlightIdx, setHighlightIdx] = useState(0);
  const [coords, setCoords] = useState<{
    top: number;
    left: number;
    width: number;
    openUpward: boolean;
  } | null>(null);

  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  const selectedOption = useMemo(
    () => options.find((o) => o.value === value) ?? null,
    [options, value]
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return options;
    return options.filter((o) => {
      if (o.label.toLowerCase().includes(q)) return true;
      if (o.sublabel && o.sublabel.toLowerCase().includes(q)) return true;
      if (o.keywords && o.keywords.toLowerCase().includes(q)) return true;
      return false;
    });
  }, [options, query]);

  const updatePosition = () => {
    const el = triggerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const estimatedHeight = 280;
    const spaceBelow = window.innerHeight - rect.bottom - 12;
    const spaceAbove = rect.top - 12;
    const openUpward = spaceBelow < estimatedHeight && spaceAbove > spaceBelow;
    const popWidth = Math.max(rect.width, 260);
    const maxLeft = Math.max(8, window.innerWidth - popWidth - 8);
    setCoords({
      top: openUpward ? rect.top - 6 : rect.bottom + 6,
      left: Math.min(rect.left, maxLeft),
      width: popWidth,
      openUpward,
    });
  };

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
    const onResizeOrScroll = () => updatePosition();
    window.addEventListener('resize', onResizeOrScroll);
    window.addEventListener('scroll', onResizeOrScroll, true);
    return () => {
      window.removeEventListener('resize', onResizeOrScroll);
      window.removeEventListener('scroll', onResizeOrScroll, true);
    };
  }, [open]);

  useEffect(() => {
    if (!open) {
      setQuery('');
      setHighlightIdx(0);
      return;
    }
    const timer = window.setTimeout(() => inputRef.current?.focus(), 10);
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (
        triggerRef.current?.contains(target) ||
        popoverRef.current?.contains(target)
      ) {
        return;
      }
      setOpen(false);
    };
    const onDocKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', onMouseDown);
    document.addEventListener('keydown', onDocKeyDown);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('mousedown', onMouseDown);
      document.removeEventListener('keydown', onDocKeyDown);
    };
  }, [open]);

  useEffect(() => {
    const firstEnabled = filtered.findIndex((o) => !o.disabled);
    setHighlightIdx(firstEnabled >= 0 ? firstEnabled : 0);
  }, [query, open, filtered]);

  const selectValue = (nextVal: string) => {
    onChange(nextVal);
    setOpen(false);
  };

  const moveHighlight = (delta: 1 | -1) => {
    if (filtered.length === 0) return;
    let next = highlightIdx;
    for (let step = 0; step < filtered.length; step++) {
      next = (next + delta + filtered.length) % filtered.length;
      if (!filtered[next]?.disabled) {
        setHighlightIdx(next);
        return;
      }
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (isImeComposingEvent(e)) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
      triggerRef.current?.focus();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveHighlight(1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveHighlight(-1);
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (filtered[highlightIdx] && !filtered[highlightIdx].disabled) {
        selectValue(filtered[highlightIdx].value);
      } else if (onCreateFromQuery && query.trim()) {
        onCreateFromQuery(query.trim());
        setOpen(false);
      }
    }
  };

  const trimmedQuery = query.trim();
  const hasExactMatch =
    trimmedQuery.length > 0 &&
    options.some((o) => o.label.toLowerCase() === trimmedQuery.toLowerCase());

  const heightCls = size === 'md' ? 'h-9 rounded-xl px-2.5 text-[12.5px]' : 'h-8 rounded-lg px-2.5 text-[12px]';

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        disabled={disabled}
        aria-haspopup="listbox"
        aria-expanded={open}
        onClick={() => {
          if (!disabled) setOpen((v) => !v);
        }}
        className={`flex w-full items-center justify-between gap-2 border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-left transition hover:border-[var(--border-strong)] focus:border-[var(--border-strong)] focus:outline-none disabled:cursor-not-allowed disabled:opacity-50 ${heightCls} ${
          open ? 'border-[var(--border-strong)] bg-[var(--bg-surface)]' : ''
        } ${className}`}
      >
        <span className="flex min-w-0 flex-1 items-center gap-2">
          {selectedOption?.dotColor && (
            <span
              className="h-2 w-2 shrink-0 rounded-full"
              style={{ backgroundColor: selectedOption.dotColor }}
            />
          )}
          <span
            className={`truncate ${
              selectedOption ? 'text-[var(--text-primary)]' : 'text-[var(--text-muted)]'
            }`}
          >
            {selectedOption ? selectedOption.label : placeholder}
          </span>
        </span>
        <ChevronDown
          className={`h-3.5 w-3.5 shrink-0 text-[var(--text-muted)] transition-transform duration-150 ${
            open ? 'rotate-180' : ''
          }`}
        />
      </button>

      {typeof document !== 'undefined' &&
        createPortal(
          <AnimatePresence>
            {open && coords && (
              <motion.div
                ref={popoverRef}
                role="listbox"
                initial={{ opacity: 0, scale: 0.98, y: coords.openUpward ? 4 : -4 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={{ opacity: 0, scale: 0.98, y: coords.openUpward ? 3 : -3 }}
                transition={{ duration: 0.13, ease: EASE_SWIFT }}
                style={{
                  position: 'fixed',
                  left: coords.left,
                  width: coords.width,
                  ...(coords.openUpward
                    ? { bottom: window.innerHeight - coords.top }
                    : { top: coords.top }),
                }}
                onKeyDown={handleKeyDown}
                className="z-[80] overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] shadow-xl"
              >
                {/* Search input */}
                <div className="flex items-center gap-1.5 border-b border-[var(--border-subtle)] px-2.5 py-2">
                  <Search className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                  <input
                    ref={inputRef}
                    type="text"
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    placeholder={searchPlaceholder}
                    className="w-full bg-transparent text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
                  />
                  {query && (
                    <button
                      type="button"
                      onClick={() => {
                        setQuery('');
                        inputRef.current?.focus();
                      }}
                      className="rounded p-0.5 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  )}
                </div>

                {/* Options list */}
                <div className="max-h-[220px] overflow-y-auto p-1">
                  {allowClear && value && !trimmedQuery && (
                    <button
                      type="button"
                      onClick={() => selectValue('')}
                      className="mb-0.5 flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-left text-[11.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
                    >
                      <span>{clearLabel}</span>
                      <X className="h-3 w-3" />
                    </button>
                  )}

                  {filtered.length === 0 ? (
                    <div className="px-3 py-4 text-center text-[12px] text-[var(--text-muted)]">
                      {emptyText}
                    </div>
                  ) : (
                    filtered.map((opt, idx) => {
                      const isSelected = opt.value === value;
                      const isHighlighted = idx === highlightIdx && !opt.disabled;
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          role="option"
                          disabled={opt.disabled}
                          aria-selected={isSelected}
                          aria-disabled={opt.disabled}
                          onMouseEnter={() => {
                            if (!opt.disabled) setHighlightIdx(idx);
                          }}
                          onClick={() => {
                            if (!opt.disabled) selectValue(opt.value);
                          }}
                          className={`flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${
                            opt.disabled
                              ? 'cursor-not-allowed opacity-45'
                              : isHighlighted
                              ? 'bg-[var(--bg-active)] text-[var(--text-primary)]'
                              : isSelected
                              ? 'bg-[var(--bg-hover)] text-[var(--text-primary)]'
                              : 'text-[var(--text-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]'
                          }`}
                        >
                          <div className="flex min-w-0 flex-1 items-center gap-2">
                            {opt.dotColor && (
                              <span
                                className="h-2 w-2 shrink-0 rounded-full"
                                style={{ backgroundColor: opt.dotColor }}
                              />
                            )}
                            <div className="min-w-0 flex-1">
                              <div className="flex items-center gap-1.5">
                                <span className="truncate text-[12px] font-medium text-[var(--text-primary)]">
                                  {opt.label}
                                </span>
                                {opt.recommended && (
                                  <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-emerald-500/12 px-1.5 py-[0.5px] text-[10px] font-medium text-emerald-700 dark:text-emerald-400">
                                    <Sparkles className="h-2.5 w-2.5" />
                                    {opt.badge || 'Recommended'}
                                  </span>
                                )}
                                {!opt.recommended && opt.badge && (
                                  <span className="max-w-[45%] shrink-0 truncate rounded bg-[var(--bg-elevated)] px-1.5 py-[0.5px] font-mono text-[10px] text-[var(--text-muted)]">
                                    {opt.badge}
                                  </span>
                                )}
                              </div>
                              {opt.sublabel && (
                                <div className="truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                                  {opt.sublabel}
                                </div>
                              )}
                            </div>
                          </div>
                          {isSelected && <Check className="h-3.5 w-3.5 shrink-0 text-[var(--text-primary)]" />}
                        </button>
                      );
                    })
                  )}
                </div>

                {/* Optional Create-from-Query footer */}
                {onCreateFromQuery && createActionLabel && trimmedQuery && !hasExactMatch && (
                  <div className="border-t border-[var(--border-subtle)] p-1">
                    <button
                      type="button"
                      onClick={() => {
                        onCreateFromQuery(trimmedQuery);
                        setOpen(false);
                      }}
                      className="flex w-full items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-left text-[12px] font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-hover)]"
                    >
                      <Plus className="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]" />
                      <span className="truncate">{createActionLabel(trimmedQuery)}</span>
                    </button>
                  </div>
                )}
              </motion.div>
            )}
          </AnimatePresence>,
          document.body
        )}
    </>
  );
};
