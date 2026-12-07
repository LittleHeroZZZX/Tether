import type { ShortcutConfig } from '../types';
import { isMacPlatform } from './platform';

const ALLOWED_CODES = new Set<string>([
  ...Array.from({ length: 26 }, (_, i) => `Key${String.fromCharCode(65 + i)}`),
  ...Array.from({ length: 10 }, (_, i) => `Digit${i}`),
  ...Array.from({ length: 12 }, (_, i) => `F${i + 1}`),
  'Space',
  'Minus',
  'Equal',
  'BracketLeft',
  'BracketRight',
  'Backslash',
  'Semicolon',
  'Quote',
  'Comma',
  'Period',
  'Slash',
  'Backquote',
  'Enter',
  'Tab',
  'Backspace',
  'Delete',
  'ArrowUp',
  'ArrowDown',
  'ArrowLeft',
  'ArrowRight',
  'Home',
  'End',
  'PageUp',
  'PageDown',
]);

const MODIFIER_CODES = new Set<string>([
  'MetaLeft',
  'MetaRight',
  'ControlLeft',
  'ControlRight',
  'AltLeft',
  'AltRight',
  'ShiftLeft',
  'ShiftRight',
  'CapsLock',
]);

export function defaultShortcutConfig(platform?: string | null): ShortcutConfig {
  const mac = isMacPlatform(platform);
  return {
    quick_add: mac ? 'Super+Shift+Space' : 'Alt+Shift+Space',
    show_app: 'Alt+Shift+KeyT',
    new_task: mac ? 'Super+KeyN' : 'Control+KeyN',
    search: mac ? 'Super+KeyF' : 'Control+KeyF',
  };
}

export interface ParsedShortcut {
  superKey: boolean;
  controlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  code: string;
}

export function normalizeCodeToken(token: string): string {
  const t = token.trim();
  if (!t) return '';
  if (/^[a-zA-Z]$/.test(t)) return `Key${t.toUpperCase()}`;
  if (/^[0-9]$/.test(t)) return `Digit${t}`;
  return t;
}

export function parseShortcutString(raw?: string | null): ParsedShortcut | null {
  const trimmed = (raw ?? '').trim();
  if (!trimmed) return null;
  const parts = trimmed.split('+').map((p) => p.trim()).filter(Boolean);
  if (parts.length === 0) return null;

  let superKey = false;
  let controlKey = false;
  let altKey = false;
  let shiftKey = false;
  let code = '';

  for (const part of parts) {
    const up = part.toUpperCase();
    if (up === 'SUPER' || up === 'CMD' || up === 'COMMAND' || up === 'META') {
      superKey = true;
    } else if (up === 'CONTROL' || up === 'CTRL') {
      controlKey = true;
    } else if (up === 'ALT' || up === 'OPTION') {
      altKey = true;
    } else if (up === 'SHIFT') {
      shiftKey = true;
    } else if (up === 'COMMANDORCONTROL' || up === 'CMDORCTRL') {
      if (isMacPlatform()) superKey = true;
      else controlKey = true;
    } else {
      if (code) return null;
      code = normalizeCodeToken(part);
    }
  }

  if (!code) return null;
  return { superKey, controlKey, altKey, shiftKey, code };
}

export function isFunctionKeyCode(code: string): boolean {
  return /^F([1-9]|1[0-2])$/.test(code);
}

/**
 * Capture a canonical accelerator string (e.g. `Super+Shift+Space`, `Alt+Shift+KeyT`)
 * from a KeyboardEvent. Returns:
 * - `{ status: 'ignore' }` for pure modifier keys
 * - `{ status: 'cancel' }` for bare Escape
 * - `{ status: 'invalid', reason: 'need_modifier' | 'unsupported' }` for bare letters or unsupported keys
 * - `{ status: 'ok', shortcut: string }` for a valid shortcut combo
 */
export function captureShortcutFromKeyboardEvent(
  e: KeyboardEvent
):
  | { status: 'ignore' }
  | { status: 'cancel' }
  | { status: 'invalid'; reason: 'need_modifier' | 'unsupported' }
  | { status: 'ok'; shortcut: string } {
  if (MODIFIER_CODES.has(e.code)) {
    return { status: 'ignore' };
  }
  if (e.code === 'Escape' && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
    return { status: 'cancel' };
  }
  if (!ALLOWED_CODES.has(e.code)) {
    return { status: 'invalid', reason: 'unsupported' };
  }

  const hasPrimaryModifier = e.metaKey || e.ctrlKey || e.altKey;
  if (!hasPrimaryModifier && !isFunctionKeyCode(e.code)) {
    return { status: 'invalid', reason: 'need_modifier' };
  }

  const parts: string[] = [];
  if (e.metaKey) parts.push('Super');
  if (e.ctrlKey) parts.push('Control');
  if (e.altKey) parts.push('Alt');
  if (e.shiftKey) parts.push('Shift');
  parts.push(e.code);
  return { status: 'ok', shortcut: parts.join('+') };
}

export function matchesShortcutEvent(e: KeyboardEvent, accelerator?: string | null): boolean {
  const parsed = parseShortcutString(accelerator);
  if (!parsed) return false;
  if (
    e.metaKey !== parsed.superKey ||
    e.ctrlKey !== parsed.controlKey ||
    e.altKey !== parsed.altKey ||
    e.shiftKey !== parsed.shiftKey
  ) {
    return false;
  }
  return e.code.toLowerCase() === parsed.code.toLowerCase();
}

function formatKeyCodeLabel(code: string, mac: boolean): string {
  if (code.startsWith('Key') && code.length === 4) return code.slice(3);
  if (code.startsWith('Digit') && code.length === 6) return code.slice(5);
  const map: Record<string, string> = {
    Space: 'Space',
    Minus: '-',
    Equal: '=',
    BracketLeft: '[',
    BracketRight: ']',
    Backslash: '\\',
    Semicolon: ';',
    Quote: "'",
    Comma: ',',
    Period: '.',
    Slash: '/',
    Backquote: '`',
    Enter: mac ? '↩' : 'Enter',
    Tab: mac ? '⇥' : 'Tab',
    Backspace: mac ? '⌫' : 'Backspace',
    Delete: mac ? '⌦' : 'Del',
    ArrowUp: '↑',
    ArrowDown: '↓',
    ArrowLeft: '←',
    ArrowRight: '→',
  };
  return map[code] ?? code;
}

export function formatShortcutDisplay(accelerator?: string | null, platform?: string | null): string {
  const parsed = parseShortcutString(accelerator);
  if (!parsed) return '';
  const mac = isMacPlatform(platform);
  const tokens: string[] = [];
  if (mac) {
    if (parsed.controlKey) tokens.push('⌃');
    if (parsed.altKey) tokens.push('⌥');
    if (parsed.shiftKey) tokens.push('⇧');
    if (parsed.superKey) tokens.push('⌘');
    tokens.push(formatKeyCodeLabel(parsed.code, true));
    return tokens.join(' ');
  }
  if (parsed.controlKey) tokens.push('Ctrl');
  if (parsed.altKey) tokens.push('Alt');
  if (parsed.shiftKey) tokens.push('Shift');
  if (parsed.superKey) tokens.push('Win');
  tokens.push(formatKeyCodeLabel(parsed.code, false));
  return tokens.join('+');
}
