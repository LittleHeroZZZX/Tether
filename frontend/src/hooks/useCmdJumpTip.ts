import { useCallback, useEffect, useRef, useState } from 'react';

const TIP_DISMISSED_KEY = 'tether.cmdJumpTipDismissed';
const CMD_JUMP_USED_COUNT_KEY = 'tether.cmdJumpUsedCount';
const AUTO_DISMISS_MS = 5500;
const REFOCUS_MIN_REMAINING_MS = 3500;
const LEARNED_USE_THRESHOLD = 3;

function isTipPermanentlyMuted(): boolean {
  try {
    if (window.localStorage.getItem(TIP_DISMISSED_KEY) === 'true') {
      return true;
    }
    const rawCount = window.localStorage.getItem(CMD_JUMP_USED_COUNT_KEY);
    const count = rawCount ? Number(rawCount) : 0;
    if (Number.isFinite(count) && count >= LEARNED_USE_THRESHOLD) {
      return true;
    }
  } catch {
    // ignore storage errors
  }
  return false;
}

export function recordCmdJumpUsed(): void {
  try {
    const rawCount = window.localStorage.getItem(CMD_JUMP_USED_COUNT_KEY);
    const count = rawCount ? Number(rawCount) : 0;
    const next = Number.isFinite(count) ? count + 1 : 1;
    window.localStorage.setItem(CMD_JUMP_USED_COUNT_KEY, String(next));
  } catch {
    // ignore storage errors
  }
}

export interface CmdJumpTipController {
  visible: boolean;
  notifyButtonJump: () => void;
  markCmdJumpUsed: () => void;
  dismissOnce: () => void;
  dismissForever: () => void;
  setHovered: (hovered: boolean) => void;
}

/**
 * Manages the non-intrusive Cmd+Click discovery toast shown when users jump to a
 * session via a button.
 *
 * Because jumping focuses another application (Antigravity / Codex), the auto-dismiss
 * timer automatically pauses while Tether is blurred or hidden and resumes when the
 * user returns, so the tip is never missed in the background.
 */
export function useCmdJumpTip(): CmdJumpTipController {
  const [visible, setVisible] = useState(false);
  const timerRef = useRef<number | null>(null);
  const startedAtRef = useRef<number | null>(null);
  const remainingRef = useRef<number>(AUTO_DISMISS_MS);
  const hoveredRef = useRef(false);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const pauseCountdown = useCallback(() => {
    clearTimer();
    if (startedAtRef.current !== null) {
      const elapsed = Date.now() - startedAtRef.current;
      remainingRef.current = Math.max(0, remainingRef.current - elapsed);
      startedAtRef.current = null;
    }
  }, [clearTimer]);

  const startCountdown = useCallback(
    (minRemainingMs?: number) => {
      clearTimer();
      if (hoveredRef.current || document.hidden || !document.hasFocus()) {
        return;
      }
      if (minRemainingMs !== undefined && remainingRef.current < minRemainingMs) {
        remainingRef.current = minRemainingMs;
      }
      if (remainingRef.current <= 0) {
        setVisible(false);
        return;
      }
      startedAtRef.current = Date.now();
      timerRef.current = window.setTimeout(() => {
        timerRef.current = null;
        startedAtRef.current = null;
        setVisible(false);
      }, remainingRef.current);
    },
    [clearTimer]
  );

  const dismissOnce = useCallback(() => {
    clearTimer();
    startedAtRef.current = null;
    setVisible(false);
  }, [clearTimer]);

  const dismissForever = useCallback(() => {
    try {
      window.localStorage.setItem(TIP_DISMISSED_KEY, 'true');
    } catch {
      // ignore storage errors
    }
    dismissOnce();
  }, [dismissOnce]);

  const notifyButtonJump = useCallback(() => {
    if (isTipPermanentlyMuted()) return;
    clearTimer();
    startedAtRef.current = null;
    remainingRef.current = AUTO_DISMISS_MS;
    setVisible(true);
    // Start counting immediately if window remains focused (e.g. split view / dual monitor).
    // If the jump switches focus to the target IDE window, `blur` will immediately pause it.
    startCountdown();
  }, [clearTimer, startCountdown]);

  const markCmdJumpUsed = useCallback(() => {
    recordCmdJumpUsed();
    dismissOnce();
  }, [dismissOnce]);

  const setHovered = useCallback(
    (hovered: boolean) => {
      hoveredRef.current = hovered;
      if (!visible) return;
      if (hovered) {
        pauseCountdown();
      } else {
        startCountdown(1800);
      }
    },
    [pauseCountdown, startCountdown, visible]
  );

  useEffect(() => {
    if (!visible) {
      clearTimer();
      startedAtRef.current = null;
      return;
    }

    const onBlur = () => pauseCountdown();
    const onFocus = () => startCountdown(REFOCUS_MIN_REMAINING_MS);
    const onVisibilityChange = () => {
      if (document.hidden) {
        pauseCountdown();
      } else {
        startCountdown(REFOCUS_MIN_REMAINING_MS);
      }
    };
    const onStorage = (e: StorageEvent) => {
      if (e.key === TIP_DISMISSED_KEY && e.newValue === 'true') {
        dismissOnce();
      }
    };

    startCountdown();
    window.addEventListener('blur', onBlur);
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisibilityChange);
    window.addEventListener('storage', onStorage);

    return () => {
      clearTimer();
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.removeEventListener('storage', onStorage);
    };
  }, [clearTimer, dismissOnce, pauseCountdown, startCountdown, visible]);

  return {
    visible,
    notifyButtonJump,
    markCmdJumpUsed,
    dismissOnce,
    dismissForever,
    setHovered,
  };
}
