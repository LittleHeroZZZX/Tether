import { useCallback, useEffect, useRef, useState } from 'react';
import { isMacPlatform } from '../utils/platform';

const CMD_HOLD_DELAY_MS = 100;

function isEditableElement(el: Element | null): boolean {
  if (!el) return false;
  const tag = el.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  if ((el as HTMLElement).isContentEditable) return true;
  return false;
}

/**
 * Tracks whether the primary modifier key (Command on macOS, Control on Windows/Linux)
 * is intentionally held down alone for Mod+Click quick-jump affordances.
 *
 * Uses a brief hold threshold (100ms) so everyday Mod+<key> chords (Copy, Find, New)
 * never flash the board, while immediate Mod+Click still works in click handlers.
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
    const mac = isMacPlatform();
    const targetKey = mac ? 'Meta' : 'Control';
    const hasMod = (e: { metaKey: boolean; ctrlKey: boolean }) => (mac ? e.metaKey : e.ctrlKey);

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === targetKey) {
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
      // If user is executing a Mod+<key> shortcut, cancel/exit jump preview immediately.
      if (hasMod(e)) {
        clearPendingTimer();
        setCmdPressed(false);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === targetKey || !hasMod(e)) {
        clearPendingTimer();
        setCmdPressed(false);
      }
    };

    const onPointerMove = (e: PointerEvent) => {
      if (!hasMod(e)) {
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
