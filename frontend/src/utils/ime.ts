import type React from 'react';

let installed = false;
let composing = false;
let lastCompositionEndAt = 0;

// macOS WKWebView / Safari can fire `compositionend` immediately (0-15ms) before
// the `keydown` / implicit `<form>` `submit` triggered by the same Enter press
// that confirmed an IME candidate. A 50ms window blocks that leaked Enter
// without ever blocking a genuine second Enter press.
const WKWEBVIEW_POST_COMPOSITION_GRACE_MS = 80;

export function installGlobalImeGuards(): void {
  if (installed || typeof window === 'undefined') return;
  installed = true;

  window.addEventListener(
    'compositionstart',
    () => {
      composing = true;
    },
    true
  );

  window.addEventListener(
    'compositionend',
    () => {
      composing = false;
      lastCompositionEndAt = performance.now();
    },
    true
  );

  window.addEventListener('blur', () => {
    composing = false;
  });

  // Prevent macOS WKWebView from implicitly submitting any <form> when Enter
  // was pressed to confirm an IME candidate.
  document.addEventListener(
    'submit',
    (e) => {
      if (isImeRecentlyComposing()) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    },
    true
  );
}

export function isImeRecentlyComposing(): boolean {
  if (composing) return true;
  return performance.now() - lastCompositionEndAt < WKWEBVIEW_POST_COMPOSITION_GRACE_MS;
}

export function isImeComposingEvent(e: KeyboardEvent | React.KeyboardEvent): boolean {
  const native = ('nativeEvent' in e ? e.nativeEvent : e) as KeyboardEvent;
  if (native.isComposing) return true;
  if (native.keyCode === 229 || native.which === 229) return true;
  if (native.key === 'Process') return true;
  return isImeRecentlyComposing();
}
