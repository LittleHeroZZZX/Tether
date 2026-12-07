import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { EditorContent, useEditor } from '@tiptap/react';
import StarterKit from '@tiptap/starter-kit';
import { TaskItem, TaskList } from '@tiptap/extension-list';
import { Placeholder } from '@tiptap/extensions';
import { Markdown } from '@tiptap/markdown';
import { Code2, Eye } from 'lucide-react';
import { isImeComposingEvent } from '../utils/ime';
import { tetherBridge } from '../bridge';

/**
 * Normalize serialized markdown from TipTap so empty documents become `""`
 * and trailing whitespace/nbsp artifacts don't trigger spurious dirty saves.
 */
function normalizeMarkdown(raw: string): string {
  const cleaned = raw.replace(/\u00a0/g, ' ').replace(/&nbsp;/g, ' ');
  if (!cleaned.trim()) return '';
  return cleaned.replace(/\n+$/, '');
}

/**
 * Heuristic to detect if plain-text clipboard content uses Markdown syntax
 * so pasting lists / headings / quotes / bold / code renders immediately.
 */
function looksLikeMarkdown(text: string): boolean {
  if (!text || text.length > 40000) return false;
  return (
    /(^|\n)\s{0,3}(#{1,6}\s|[-*+]\s(\[[ xX]\]\s)?|\d+\.\s|>\s|```|---+\s*$)/m.test(text) ||
    /(\*\*[^*\n]+\*\*|`[^`\n]+`|\[[^\]\n]+\]\(https?:\/\/[^)\s]+\))/.test(text)
  );
}

export interface AutoResizeTextareaProps
  extends Omit<React.TextareaHTMLAttributes<HTMLTextAreaElement>, 'onChange'> {
  value: string;
  onChange: (value: string) => void;
  minRows?: number;
  maxHeight?: number;
  submitOnEnter?: boolean;
  onSubmitKey?: () => void;
}

/**
 * Encapsulated auto-resizing plain-text multiline input with tight WKWebView-safe
 * line-height/caret proportions and IME composition handling.
 */
export const AutoResizeTextarea: React.FC<AutoResizeTextareaProps> = ({
  value,
  onChange,
  minRows = 1,
  maxHeight,
  submitOnEnter = false,
  onSubmitKey,
  onKeyDown,
  className = '',
  style,
  ...rest
}) => {
  const ref = useRef<HTMLTextAreaElement | null>(null);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = 'auto';
    const nextHeight = maxHeight ? Math.min(el.scrollHeight, maxHeight) : el.scrollHeight;
    el.style.height = `${Math.max(nextHeight, 22)}px`;
  }, [value, maxHeight]);

  return (
    <textarea
      ref={ref}
      rows={minRows}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={(e) => {
        if (isImeComposingEvent(e)) return;
        if (submitOnEnter && e.key === 'Enter' && !e.shiftKey) {
          e.preventDefault();
          if (onSubmitKey) {
            onSubmitKey();
          } else {
            e.currentTarget.blur();
          }
          return;
        }
        onKeyDown?.(e);
      }}
      style={{
        overflowY: maxHeight ? 'auto' : 'hidden',
        ...style,
      }}
      className={`tether-plain-textarea w-full resize-none ${className}`}
      {...rest}
    />
  );
};

export interface MarkdownEditorProps {
  value: string;
  onChange: (markdown: string) => void;
  onFocus?: () => void;
  onBlur?: () => void;
  onOpenURL?: (url: string) => void;
  /** Changing resetKey forces a clean reload from `value` (e.g. switching task.id) */
  resetKey?: string;
  placeholder?: string;
  tone?: 'default' | 'emerald' | 'elevated';
  minHeight?: number;
  maxHeight?: number;
  showSourceToggle?: boolean;
  sourceToggleTitles?: { raw: string; rich: string };
  className?: string;
}

/**
 * Reusable live-Markdown WYSIWYG editor built on TipTap v3 + @tiptap/markdown.
 *
 * - Renders headings, bold/italic/strike, inline code, fenced code blocks,
 *   bullet/ordered/task lists, blockquotes, and clickable links in-place.
 * - Uses ProseMirror contenteditable blocks so WKWebView draws crisp,
 *   glyph-height carets instead of bloated <textarea> line-box carets.
 * - Round-trips cleanly to Markdown strings compatible with SQLite, MCP, and Reminders.
 */
export const MarkdownEditor: React.FC<MarkdownEditorProps> = ({
  value,
  onChange,
  onFocus,
  onBlur,
  onOpenURL,
  resetKey,
  placeholder = '',
  tone = 'default',
  minHeight = 84,
  maxHeight = 300,
  showSourceToggle = true,
  sourceToggleTitles,
  className = '',
}) => {
  const [sourceMode, setSourceMode] = useState(false);
  const [focused, setFocused] = useState(false);
  const focusedRef = useRef(false);
  const lastEmittedRef = useRef<string>(normalizeMarkdown(value));
  const lastResetKeyRef = useRef<string | undefined>(resetKey);
  const onChangeRef = useRef(onChange);
  const onFocusRef = useRef(onFocus);
  const onBlurRef = useRef(onBlur);
  const onOpenURLRef = useRef(onOpenURL);
  const placeholderRef = useRef(placeholder);
  const editorRef = useRef<ReturnType<typeof useEditor>>(null);

  onChangeRef.current = onChange;
  onFocusRef.current = onFocus;
  onBlurRef.current = onBlur;
  onOpenURLRef.current = onOpenURL;
  placeholderRef.current = placeholder;

  const extensions = useMemo(
    () => [
      StarterKit.configure({
        heading: { levels: [1, 2, 3] },
        link: {
          openOnClick: false,
          autolink: true,
          linkOnPaste: true,
          HTMLAttributes: {
            rel: 'noopener noreferrer',
            target: '_blank',
          },
        },
      }),
      TaskList,
      TaskItem.configure({ nested: true }),
      Placeholder.configure({
        placeholder: () => placeholderRef.current,
        emptyEditorClass: 'is-editor-empty',
      }),
      Markdown.configure({
        markedOptions: {
          gfm: true,
          breaks: true,
        },
      }),
    ],
    []
  );

  const editor = useEditor({
    extensions,
    content: value || '',
    contentType: 'markdown',
    immediatelyRender: true,
    editorProps: {
      attributes: {
        class: 'tether-md-prose focus:outline-none',
        spellcheck: 'false',
      },
      handleKeyDown: (view, event) => {
        if (event.isComposing || event.keyCode === 229) return false;
        if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
          event.preventDefault();
          (view.dom as HTMLElement).blur();
          return true;
        }
        return false;
      },
      handleClick: (_view, _pos, event) => {
        const target = event.target as HTMLElement | null;
        const anchor = target?.closest('a');
        if (anchor) {
          const href = anchor.getAttribute('href');
          if (href && /^https?:\/\//i.test(href)) {
            event.preventDefault();
            if (onOpenURLRef.current) {
              onOpenURLRef.current(href);
            } else {
              void tetherBridge.openURL(href);
            }
            return true;
          }
        }
        return false;
      },
      handlePaste: (_view, event) => {
        const dt = event.clipboardData;
        if (!dt) return false;
        const html = dt.getData('text/html');
        const text = dt.getData('text/plain');
        if (!html && text && looksLikeMarkdown(text)) {
          event.preventDefault();
          editorRef.current?.commands.insertContent(text, { contentType: 'markdown' });
          return true;
        }
        return false;
      },
    },
    onUpdate: ({ editor: ed }) => {
      const md = normalizeMarkdown(ed.getMarkdown());
      lastEmittedRef.current = md;
      onChangeRef.current(md);
    },
    onFocus: () => {
      focusedRef.current = true;
      setFocused(true);
      onFocusRef.current?.();
    },
    onBlur: () => {
      focusedRef.current = false;
      setFocused(false);
      onBlurRef.current?.();
    },
  });

  editorRef.current = editor;

  // Sync external updates (e.g. switching selected task, or agent updating milestones via MCP)
  useEffect(() => {
    if (!editor || editor.isDestroyed) return;
    const normalized = normalizeMarkdown(value);
    const keyChanged = lastResetKeyRef.current !== resetKey;
    if (keyChanged) {
      lastResetKeyRef.current = resetKey;
      setSourceMode(false);
      lastEmittedRef.current = normalized;
      editor.commands.setContent(normalized, { contentType: 'markdown', emitUpdate: false });
      return;
    }
    if (!focusedRef.current && normalized !== lastEmittedRef.current) {
      lastEmittedRef.current = normalized;
      editor.commands.setContent(normalized, { contentType: 'markdown', emitUpdate: false });
    }
  }, [editor, value, resetKey]);

  const toggleSourceMode = () => {
    if (sourceMode) {
      // Returning from raw Markdown to rich view: push latest text into TipTap
      const normalized = normalizeMarkdown(value);
      lastEmittedRef.current = normalized;
      editor?.commands.setContent(normalized, { contentType: 'markdown', emitUpdate: false });
      setSourceMode(false);
    } else {
      setSourceMode(true);
    }
  };

  const containerToneClass =
    tone === 'emerald'
      ? focused
        ? 'border-emerald-500/50 bg-emerald-500/[0.04] dark:bg-emerald-500/[0.06]'
        : 'border-emerald-500/25 bg-emerald-500/[0.04] dark:bg-emerald-500/[0.06]'
      : tone === 'elevated'
        ? focused
          ? 'border-[var(--border-strong)] bg-[var(--bg-elevated)]'
          : 'border-[var(--border-subtle)] bg-[var(--bg-elevated)]'
        : focused
          ? 'border-[var(--border-strong)] bg-[var(--bg-surface)]'
          : 'border-[var(--border-subtle)] bg-[var(--bg-surface)]';

  return (
    <div
      className={`tether-md-editor group relative w-full rounded-xl border transition-colors ${containerToneClass} ${className}`}
      onClick={(e) => {
        if (sourceMode) return;
        const target = e.target as HTMLElement;
        if (target.closest('button') || target.closest('a') || target.closest('input')) return;
        if (editor && !editor.isFocused) {
          editor.commands.focus('end');
        }
      }}
    >
      {showSourceToggle && (
        <button
          type="button"
          tabIndex={-1}
          onMouseDown={(e) => e.preventDefault()}
          onClick={toggleSourceMode}
          title={
            sourceMode
              ? (sourceToggleTitles?.rich ?? 'Markdown preview')
              : (sourceToggleTitles?.raw ?? 'Markdown source')
          }
          className={`absolute right-1.5 top-1.5 z-10 inline-flex h-5.5 items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-elevated)]/90 px-1.5 text-[10px] font-medium text-[var(--text-muted)] backdrop-blur-xs transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] ${
            sourceMode || focused ? 'opacity-90' : 'opacity-0 group-hover:opacity-90'
          }`}
        >
          {sourceMode ? <Eye className="h-3 w-3" /> : <Code2 className="h-3 w-3" />}
          <span>{sourceMode ? 'Rich' : 'MD'}</span>
        </button>
      )}

      {sourceMode ? (
        <AutoResizeTextarea
          value={value}
          onChange={(next) => {
            lastEmittedRef.current = normalizeMarkdown(next);
            onChange(next);
          }}
          onFocus={() => {
            focusedRef.current = true;
            setFocused(true);
            onFocus?.();
          }}
          onBlur={() => {
            focusedRef.current = false;
            setFocused(false);
            onBlur?.();
          }}
          onKeyDown={(e) => {
            if (isImeComposingEvent(e)) return;
            if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
              e.preventDefault();
              e.currentTarget.blur();
            }
          }}
          placeholder={placeholder}
          maxHeight={maxHeight}
          style={{ minHeight }}
          className="block w-full bg-transparent p-3 pr-14 font-mono text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
        />
      ) : (
        <div
          className="overflow-y-auto px-3 py-2.5 cursor-text"
          style={{ minHeight, maxHeight }}
        >
          <EditorContent editor={editor} />
        </div>
      )}
    </div>
  );
};
