export type TetherPlatform = 'macos' | 'windows' | 'linux';

let cachedRuntimePlatform: TetherPlatform | null = null;

export function setRuntimePlatform(platform?: string | null): void {
  if (platform === 'macos' || platform === 'windows' || platform === 'linux') {
    cachedRuntimePlatform = platform;
  }
}

export function detectPlatform(explicit?: string | null): TetherPlatform {
  if (explicit === 'macos' || explicit === 'windows' || explicit === 'linux') {
    cachedRuntimePlatform = explicit;
    return explicit;
  }
  if (cachedRuntimePlatform) {
    return cachedRuntimePlatform;
  }
  if (typeof navigator !== 'undefined') {
    const ua = `${navigator.userAgent ?? ''} ${navigator.platform ?? ''}`.toLowerCase();
    if (ua.includes('win')) return 'windows';
    if (ua.includes('mac')) return 'macos';
    if (ua.includes('linux')) return 'linux';
  }
  return 'macos';
}

export function isMacPlatform(explicit?: string | null): boolean {
  return detectPlatform(explicit) === 'macos';
}

export function isWindowsPlatform(explicit?: string | null): boolean {
  return detectPlatform(explicit) === 'windows';
}

export function isPrimaryModEvent(
  e: { metaKey: boolean; ctrlKey: boolean },
  explicit?: string | null
): boolean {
  return isMacPlatform(explicit) ? e.metaKey : e.ctrlKey;
}

export function modKeyLabel(explicit?: string | null): string {
  return isMacPlatform(explicit) ? '⌘' : 'Ctrl';
}

export function quickAddShortcutLabel(explicit?: string | null): string {
  return isMacPlatform(explicit) ? '⌘ ⇧ Space' : 'Alt+Shift+Space';
}
