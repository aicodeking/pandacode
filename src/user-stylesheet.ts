/** Settings → Appearance → Custom stylesheet (#637): an opt-in local CSS file applied after the
 * app's own styles. No scripts, no network; the file is sanitized on both sides of the IPC. */
import { call } from './bridge';
import { sanitizeUserCss } from './user-stylesheet-css';

const preferenceKey = 'pandacode.userStylesheet';
const styleId = 'user-stylesheet';
export const USER_STYLESHEET_CHANGE = 'pandacode:user-stylesheet';

type UserStylesheetRead = { path: string; exists: boolean; css: string; bytes: number };
export type UserStylesheetState = { enabled: boolean; path: string; exists: boolean; bytes: number; error: string | null };

/** Off until the user turns it on, the way Solid surfaces keeps its own choice. */
let state: UserStylesheetState = { enabled: false, path: '', exists: false, bytes: 0, error: null };

export function userStylesheetEnabled(): boolean { return state.enabled; }

export function userStylesheetState(): UserStylesheetState { return { ...state }; }

/** One sentence for Settings: off, loading, missing, loaded, or why it failed. */
export function userStylesheetStatusText(current: UserStylesheetState = state): string {
  if (!current.enabled) return 'Off. PandaCode does not read user.css until you turn this on.';
  if (current.error) return `Could not load user.css: ${current.error}`;
  if (!current.path) return 'Looking for user.css…';
  if (!current.exists) return `No file at ${current.path}. Create user.css there, then choose Reload.`;
  return `Loaded ${formatBytes(current.bytes)} from ${current.path}.`;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
}

/** Injects the sanitized text as the last stylesheet in the document, so its rules win ties. */
export function applyUserStylesheet(css: string): void {
  if (typeof document === 'undefined') return;
  let element = document.getElementById(styleId) as HTMLStyleElement | null;
  if (!element) {
    element = document.createElement('style');
    element.id = styleId;
    document.head.append(element);
  }
  element.textContent = sanitizeUserCss(css);
  document.documentElement.dataset.userStylesheet = 'active';
}

export function clearUserStylesheet(): void {
  if (typeof document === 'undefined') return;
  document.getElementById(styleId)?.remove();
  delete document.documentElement.dataset.userStylesheet;
}

function announce(): void {
  window.dispatchEvent(new Event(USER_STYLESHEET_CHANGE));
}

/** Reads the file through the desktop app and applies it when the choice is on. Never throws: the
 * failure text lands in Settings instead. */
export async function loadUserStylesheet(): Promise<UserStylesheetState> {
  if (!state.enabled) {
    clearUserStylesheet();
    state = { ...state, error: null };
    return userStylesheetState();
  }
  try {
    const read = await call<UserStylesheetRead>('user_stylesheet_read');
    if (!state.enabled) return userStylesheetState();
    state = { enabled: true, path: read.path, exists: read.exists, bytes: read.bytes, error: null };
    if (read.exists) applyUserStylesheet(read.css);
    else clearUserStylesheet();
  } catch (error) {
    state = { ...state, exists: false, bytes: 0, error: error instanceof Error ? error.message : String(error) };
    clearUserStylesheet();
    if (typeof document !== 'undefined') document.documentElement.dataset.userStylesheet = 'error';
  }
  announce();
  return userStylesheetState();
}

export function setUserStylesheetEnabled(enabled: boolean): void {
  state = { ...state, enabled };
  try {
    if (enabled) localStorage.setItem(preferenceKey, '1');
    else localStorage.removeItem(preferenceKey);
  } catch { /* Keep the choice for this launch. */ }
  announce();
  if (enabled) void loadUserStylesheet();
  else clearUserStylesheet();
}

/** Applies the saved choice at startup; a saved "on" choice reads the file once. */
export function restoreUserStylesheet(): void {
  let enabled = false;
  try { enabled = localStorage.getItem(preferenceKey) === '1'; } catch { /* Off. */ }
  state = { ...state, enabled };
  if (enabled) void loadUserStylesheet();
}
