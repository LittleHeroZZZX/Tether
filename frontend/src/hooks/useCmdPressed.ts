import { useCallback, useEffect, useRef, useState } from 'react';

const CMD_HOLD_DELAY_MS = 100;

function isEditableElement(el: Element | null): boolean {
  if (!el) return false;
  const tag = el.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if ((el as HTMLElement).isContentEditable) return true;
  return false;
}

/**
 * Tracks whether the macOS Command (Meta) key is intentionally held down alone
 * for Cmd+Click quick-jump affordances.
 *
 * Uses a brief hold threshold (100ms) so everyday Cmd+<key> chords (Cmd+C,
 * Cmd+F, Cmd+N, Cmd+Tab) never flash the board, while immediate Cmd+Click
 * still works in click handlers via `e.metaKey`.
 *
 * Automatically clears when:
 * - Meta key is released
 * - Another key is pressed with Meta (e.g. Cmd+K, Cmd+C, Cmd+Tab)
 * - Window blurs or becomes hidden (critical when jumping to another app)
 * - Pointer moves without `metaKey` held (safety net)
 */
export function useCmdPressed(): [boolean, () => void] {
  const [cmdPressed, setCmdPressed] = useState(false);
  const timerRef = useRef<number | null>(null);

  const clearPendingTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const reset = useCallback(() => {
    clearPendingTimer();
    setCmdPressed(false);
  }, [clearPendingTimer]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Meta') {
        if (e.repeat) return;
        if (isEditableElement(document.activeElement)) return;
        clearPendingTimer();
        timerRef.current = window.setTimeout(() => {
          timerRef.current = null;
          if (!document.hidden && !isEditableElement(document.activeElement)) {
            setCmdPressed(true);
          }
        }, CMD_HOLD_DELAY_MS);
        return;
      }
      // If user is executing a Cmd+<key> shortcut, cancel/exit jump preview immediately.
      if (e.metaKey) {
        clearPendingTimer();
        setCmdPressed(false);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === 'Meta' || !e.metaKey) {
        clearPendingTimer();
        setCmdPressed(false);
      }
    };

    const onPointerMove = (e: PointerEvent) => {
      if (!e.metaKey) {
        setCmdPressed((prev) => (prev ? false : prev));
      }
    };

    const onBlur = () => {
      clearPendingTimer();
      setCmdPressed(false);
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        clearPendingTimer();
        setCmdPressed(false);
      }
    };

    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('pointermove', onPointerMove, { passive: true });
    window.addEventListener('blur', onBlur);
    window.addEventListener('contextmenu', onBlur);
    document.addEventListener('visibilitychange', onVisibilityChange);

    return () => {
      clearPendingTimer();
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('contextmenu', onBlur);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [clearPendingTimer]);

  return [cmdPressed, reset];
}
