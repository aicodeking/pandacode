/** Tracks native composition from entry.ts, before the workspace can move the launch field. */
let composing: Promise<void> | undefined;
let watchedField: HTMLTextAreaElement | undefined;
let clearComposing: (() => void) | undefined;
let stopWatching: (() => void) | undefined;

export const BOOT_QUEUED_STATUS_ID = 'boot-prompt-status';
export const BOOT_QUEUED_STATUS_TEXT = 'Sending when ready';
export const BOOT_SEND_QUEUED = 'data-send-queued';

/** Stages the queued state before the retained field is adopted by the workspace composer. */
export function stageLaunchSendQueued(field: HTMLTextAreaElement, queued: boolean): void {
  field.readOnly = queued;
  field.toggleAttribute(BOOT_SEND_QUEUED, queued);
  if (queued) field.setAttribute('aria-busy', 'true');
  else field.removeAttribute('aria-busy');
  setBootSendQueuedStatus(field, queued);
}

export function launchComposition(): Promise<void> | undefined {
  if (composing && watchedField && !watchedField.isConnected) clearComposing?.();
  return composing;
}

export function watchLaunchComposition(field: HTMLTextAreaElement): void {
  releaseLaunchComposition();
  watchedField = field;
  let active = false;
  let endTimer: number | undefined;
  let finish: (() => void) | undefined;
  let disconnectWatch: MutationObserver | undefined;
  const clear = (): void => {
    active = false;
    if (endTimer !== undefined) { window.clearTimeout(endTimer); endTimer = undefined; }
    disconnectWatch?.disconnect();
    disconnectWatch = undefined;
    composing = undefined;
    const resolve = finish;
    finish = undefined;
    resolve?.();
  };
  clearComposing = clear;
  const watchDisconnect = (): void => {
    if (disconnectWatch || typeof MutationObserver !== 'function') return;
    const root = field.ownerDocument.documentElement ?? field.ownerDocument;
    disconnectWatch = new MutationObserver(() => {
      if (!field.isConnected) clear();
    });
    disconnectWatch.observe(root, { childList: true, subtree: true });
  };
  const start = (): void => {
    if (!field.isConnected) { clear(); return; }
    active = true;
    if (endTimer !== undefined) { window.clearTimeout(endTimer); endTimer = undefined; }
    composing ??= new Promise<void>(resolve => { finish = resolve; });
    watchDisconnect();
  };
  const end = (): void => {
    active = false;
    if (endTimer !== undefined) window.clearTimeout(endTimer);
    // Let the editor apply the committed input before reading or moving its textarea.
    endTimer = window.setTimeout(() => {
      endTimer = undefined;
      if (!active) clear();
    }, 0);
  };
  field.addEventListener('compositionstart', start);
  field.addEventListener('compositionend', end);
  stopWatching = () => {
    field.removeEventListener('compositionstart', start);
    field.removeEventListener('compositionend', end);
    if (watchedField === field) watchedField = undefined;
    clear();
    if (clearComposing === clear) clearComposing = undefined;
  };
}

export function releaseLaunchComposition(): void {
  stopWatching?.();
  stopWatching = undefined;
  clearComposing?.();
  clearComposing = undefined;
  watchedField = undefined;
}

/** Visually hidden polite live region that announces a queued launch Enter before styles or the workspace load. */
export function ensureBootQueuedStatus(doc: Document = document): HTMLElement {
  const existing = doc.getElementById(BOOT_QUEUED_STATUS_ID);
  if (existing) return existing;
  const status = doc.createElement('span');
  status.id = BOOT_QUEUED_STATUS_ID;
  status.className = 'sr-only';
  status.setAttribute('role', 'status');
  status.setAttribute('aria-live', 'polite');
  status.style.position = 'absolute';
  status.style.width = '1px';
  status.style.height = '1px';
  status.style.padding = '0';
  status.style.margin = '-1px';
  status.style.overflow = 'hidden';
  status.style.whiteSpace = 'nowrap';
  status.style.border = '0';
  (doc.body ?? doc.documentElement).append(status);
  return status;
}

/** Announces or clears the queued-send status and links it to `field` via `aria-describedby`. */
export function setBootSendQueuedStatus(field: HTMLTextAreaElement, queued: boolean): void {
  const doc = field.ownerDocument;
  const tokens = (field.getAttribute('aria-describedby') ?? '').split(/\s+/).filter(token => token && token !== BOOT_QUEUED_STATUS_ID);
  if (queued) {
    const status = ensureBootQueuedStatus(doc);
    if (status.textContent !== BOOT_QUEUED_STATUS_TEXT) status.textContent = BOOT_QUEUED_STATUS_TEXT;
    tokens.push(BOOT_QUEUED_STATUS_ID);
    field.setAttribute('aria-describedby', tokens.join(' '));
  } else {
    const status = doc.getElementById(BOOT_QUEUED_STATUS_ID);
    if (status?.textContent) status.textContent = '';
    if (tokens.length) field.setAttribute('aria-describedby', tokens.join(' '));
    else field.removeAttribute('aria-describedby');
  }
}

export function removeBootQueuedStatus(doc: Document = document): void {
  doc.getElementById(BOOT_QUEUED_STATUS_ID)?.remove();
}
