/* Launch typing: index.html paints a composer field (#boot-prompt, autofocus) before any script loads, so keys typed
 * while the app starts echo natively at once instead of queueing behind boot. With no thread drawn yet it waits in the
 * composer area, styled as the composer (park). Its destination replaces its fresh prompt with that element (adopt),
 * preserving its text, caret and focus. An explicit creation press reserves it for that draft; an active IME holds
 * the field in place until the editor has committed.
 *
 * Enter (no Shift, not an IME commit) in the launch field queues its text as a message: the field holds still
 * (read-only). The composer that adopts it sends it once it can take input, but only into a thread the launch box
 * stood for: an explicit New-task draft with no saved text that is not running (host.fresh). Boot restoring an older thread, a running
 * one, or one with a saved draft keeps the launch text as that thread's draft (after the saved one), unsent and editable,
 * since the reader never chose to send into it. Before this module loads (only
 * index.html is up, and its CSP allows no inline script) entry.ts's handler queues it the same way, marking the field
 * `data-send-queued`; this module detaches that handler (`window.__bootEnter`) and carries its queued state on.
 *
 * A boot that draws no composer drops the field (drop) but keeps what was typed: the next composer drawn takes it as
 * its draft, after any saved one, and a queued Enter is not sent into a thread the reader never saw. */
import { DRAFT_PREFIX, decodeDraft, MAX_DRAFT_CHARS, type PersistedDrafts } from './launch-restore.ts';
import { isImeKey } from './ime-key.ts';
import { BOOT_SEND_QUEUED, ensureBootQueuedStatus, launchComposition, releaseLaunchComposition, removeBootQueuedStatus, setBootSendQueuedStatus } from './startup/launch-input.ts';

export type BootCaret = { start: number; end: number; direction: 'forward' | 'backward' | 'none'; focused: boolean };

export interface BootPromptHost {
  /** The composer area the field waits in. */
  composerArea(): HTMLElement;
  redraw(): void;
  /** The freshly drawn composer prompt. */
  prompt(): HTMLTextAreaElement | null;
  /** Saves a thread's draft. */
  saveDraft(sessionId: string, text: string): PersistedDrafts;
  /** A New task or New chat pressed during launch, or a task being created: boot waits for it before dropping. */
  pending(): Promise<unknown> | undefined;
  /** Sends the adopted prompt's text as Enter would. */
  submit(): void;
  /** The thread is an explicit New-task draft and not running: a queued launch Enter may send into it. */
  fresh(sessionId: string): boolean;
  /** Settles once boot is over (undefined after): a queued send waits for it, as the thread's sends need its state. */
  booted(): Promise<unknown> | undefined;
}

export interface BootPrompt {
  /** An explicit creation press owns the launch field until its draft can take it. */
  reserve(): void;
  bind(sessionId: string): void;
  /** A pending receipt follows the adopted text when its task id changes. */
  moveDraft(from: string, to: string): void;
  /** Keep the launch field in place until its destination can adopt it. */
  keepFor(sessionId: string | undefined): boolean;
  /** The boot field's caret and focus, read before a redraw detaches it (a detached field has lost focus). */
  readCaret(): BootCaret | undefined;
  /** No thread to draw yet: the boot field waits in the composer area. False once boot no longer has one. */
  park(): boolean;
  /** Swaps the boot field in for the freshly drawn prompt (or, once dropped, hands its text over). Returns the text the
   *  prompt now holds, undefined when there was nothing to adopt. */
  adopt(caret: BootCaret | undefined, sessionId: string, draft: string): string | undefined;
  /** Boot is over: drops the field once no pending press is left to adopt it. */
  settle(): void;
  /** Boot ended with no composer drawn: the field goes, its text carried to the next composer. */
  drop(): void;
}

/** entry.ts's launch Enter handler, attached at first script run; this module takes the field over from it. */
type BootEnterWindow = Window & { __bootEnter?: { detach(): void } };

/** The launch text after the thread's saved draft, on a new line. */
const joined = (draft: string, typed: string): string => draft && typed ? `${draft}\n${typed}` : draft || typed;

/** Gives a moved field back its caret (shifted by `offset`) and, if it had it, the keyboard. */
function restoreCaret(field: HTMLTextAreaElement, caret: BootCaret, offset = 0): void {
  if (caret.focused && !field.disabled) field.focus({ preventScroll: true });
  field.setSelectionRange(caret.start + offset, caret.end + offset, caret.direction);
}

/** Runs `send` once `field` can take input (a thread still loading draws its prompt disabled); never if it leaves. Read
 *  after the composer that adopted it has finished drawing (it sets `disabled` after the swap). */
function whenEnabled(field: HTMLTextAreaElement, send: () => void, abort?: () => void): void {
  queueMicrotask(() => {
    if (!field.isConnected) { abort?.(); return; }
    if (field.disabled) watchEnabled(field, send, abort); else send();
  });
}
function watchEnabled(field: HTMLTextAreaElement, send: () => void, abort?: () => void): void {
  const watch = new MutationObserver(() => {
    if (!field.isConnected) { watch.disconnect(); abort?.(); return; }
    if (field.disabled) return;
    watch.disconnect(); send();
  });
  watch.observe(field, { attributes: true, attributeFilter: ['disabled'] });
}

let activeBootPrompt: BootPrompt | undefined;

/** Delegates to the active launch field's `keepFor`, when one is still live. */
export function keepActiveBootPromptFor(sessionId: string | undefined): boolean {
  return activeBootPrompt?.keepFor(sessionId) ?? false;
}

export function createBootPrompt(host: BootPromptHost, root: ParentNode = document): BootPrompt {
  let field = root.querySelector<HTMLTextAreaElement>('#boot-prompt') ?? undefined;
  /** Launch text kept from a dropped field, for the next composer drawn. */
  let carried: string | undefined;
  let reserved = false;
  let destination: string | undefined;
  let redrawAfterComposition = false;
  const token = (window as Window & { __pandacodeBootToken?: string }).__pandacodeBootToken;
  const recovered = token?.startsWith('recovered:');
  // The previous page may have flushed its draft just before losing the receipt.
  const merge = (draft: string, typed: string): string =>
    recovered && (draft === typed || draft.endsWith('\n' + typed)) ? draft : joined(draft, typed);
  /** Both the AppKit handoff and entry.ts can stage an Enter before the workspace owns the field. */
  let sendQueued = field?.hasAttribute(BOOT_SEND_QUEUED) ?? false;
  (window as BootEnterWindow).__bootEnter?.detach();
  (window as BootEnterWindow).__bootEnter = undefined;
  if (field) {
    ensureBootQueuedStatus(field.ownerDocument);
    if (sendQueued) {
      field.removeAttribute(BOOT_SEND_QUEUED);
      setBootSendQueuedStatus(field, true);
    }
  } else if (root instanceof Document) {
    removeBootQueuedStatus(root);
  }

  const onKeydown = (event: KeyboardEvent): void => {
    if (event.defaultPrevented || event.shiftKey || event.altKey || event.metaKey || event.ctrlKey || isImeKey(event) || launchComposition()) return;
    const target = event.currentTarget as HTMLTextAreaElement;
    if (event.key === 'Escape') {
      if (!sendQueued) return;
      event.preventDefault();
      sendQueued = false;
      target.readOnly = false;
      target.removeAttribute('aria-busy');
      target.removeAttribute(BOOT_SEND_QUEUED);
      setBootSendQueuedStatus(target, false);
      return;
    }
    if (event.key !== 'Enter') return;
    event.preventDefault();
    if (!target.value.trim()) return;
    sendQueued = true;
    target.readOnly = true;
    target.setAttribute('aria-busy', 'true');
    setBootSendQueuedStatus(target, true);
  };
  field?.addEventListener('keydown', onKeydown);
  const release = (element: HTMLTextAreaElement): void => {
    element.removeEventListener('keydown', onKeydown);
    releaseLaunchComposition();
  };

  function readCaret(): BootCaret | undefined {
    return field && { start: field.selectionStart, end: field.selectionEnd, direction: field.selectionDirection ?? 'none', focused: document.activeElement === field };
  }
  function park(): boolean {
    const composer = field?.closest<HTMLElement>('.composer'), area = host.composerArea();
    if (!field || !composer) return false;
    if (launchComposition()) return true;
    if (composer.parentElement === area && area.childElementCount === 1) return true;
    const caret = readCaret()!;
    area.replaceChildren(composer);
    document.getElementById('boot-composer')?.remove();
    restoreCaret(field, caret);
    return true;
  }
  function keepFor(sessionId: string | undefined): boolean {
    if (!field) return false;
    if (reserved && (!destination || destination !== sessionId)) return park();
    const composing = launchComposition();
    if (!composing) return false;
    if (!redrawAfterComposition) {
      redrawAfterComposition = true;
      void composing.then(() => { redrawAfterComposition = false; if (field) host.redraw(); });
    }
    return true;
  }
  function finishLaunch(): void {
    if (token) void import('./bridge').then(({ call }) => call('native_boot_saved', { token }))
      .catch(error => {
        console.warn('Could not release the launch draft', error);
        document.addEventListener('visibilitychange', finishLaunch, { once: true });
      });
  }
  let launchDraftId: string;
  function saveLaunch(sessionId: string, text: string): void {
    const drafts = host.saveDraft(sessionId, text);
    if (!token) return;
    launchDraftId = sessionId;
    // set() normally coalesces typing. A window close can quit before its timer fires.
    drafts.flush();
    const check = (): void => {
      const sessionId = launchDraftId;
      const current = drafts.has(sessionId) ? drafts.get(sessionId) : undefined;
      // A send, discard or draft excluded by storage policy has no pending write.
      if (drafts.keepsDrafts && current?.trim() && current.length <= MAX_DRAFT_CHARS) {
        const key = DRAFT_PREFIX + (drafts.newTaskKey(sessionId) ?? sessionId);
        let saved = false;
        try { saved = decodeDraft(localStorage.getItem(key))?.text === current; } catch { /* unavailable */ }
        if (!saved) {
          // Even the eviction retry failed. Recheck after the normal hide flush,
          // including when a send or discard has since removed the draft.
          document.addEventListener('visibilitychange', check, { once: true });
          return;
        }
      }
      finishLaunch();
    };
    check();
  }
  /** A dropped field's text becomes the fresh prompt's draft; the caret goes to its end, focus untouched. */
  function handOver(fresh: HTMLTextAreaElement, sessionId: string, draft: string): string {
    const text = merge(draft, carried!);
    carried = undefined;
    fresh.value = text;
    saveLaunch(sessionId, text);
    fresh.setSelectionRange(text.length, text.length);
    return text;
  }
  function adopt(caret: BootCaret | undefined, sessionId: string, draft: string): string | undefined {
    const boot = field, fresh = host.prompt();
    if (!boot && carried !== undefined && fresh) return handOver(fresh, sessionId, draft);
    if (!boot || !caret || !fresh || fresh === boot) return undefined;
    field = undefined;
    if (activeBootPrompt === api) activeBootPrompt = undefined;
    release(boot);
    document.getElementById('boot-composer')?.remove();
    // The fresh prompt's attributes replace the boot field's, read-only and aria-busy from a queued Enter included.
    for (const name of boot.getAttributeNames()) boot.removeAttribute(name);
    for (const name of fresh.getAttributeNames()) boot.setAttribute(name, fresh.getAttribute(name)!);
    fresh.replaceWith(boot);
    const typed = boot.value, text = merge(draft, typed);
    if (boot.value !== text) boot.value = text;
    if (typed) saveLaunch(sessionId, text);
    else finishLaunch();
    restoreCaret(boot, caret, text.length - typed.length);
    // Queued for a thread that is not a fresh, empty new task: the text stays as its draft, the field editable again
    // (the read-only and aria-busy attributes went with the boot field's own above).
    if (sendQueued && (recovered || draft.trim() || !host.fresh(sessionId))) sendQueued = false;
    if (sendQueued) {
      sendQueued = false;
      boot.readOnly = true;
      boot.setAttribute('aria-busy', 'true');
      setBootSendQueuedStatus(boot, true);
      let cancelled = false;
      const cancelAdoptedSend = (event: KeyboardEvent): void => {
        if (event.defaultPrevented || event.key !== 'Escape' || event.shiftKey || event.altKey || event.metaKey || event.ctrlKey || isImeKey(event) || launchComposition()) return;
        const active = boot.ownerDocument.activeElement;
        if (event.target !== boot && !(boot.disabled && (!active || active === boot.ownerDocument.body || active === boot.ownerDocument.documentElement))) return;
        event.preventDefault();
        cancelled = true;
        unlock();
      };
      const unlock = (): void => {
        boot.removeEventListener('keydown', cancelAdoptedSend);
        boot.ownerDocument.removeEventListener('keydown', cancelAdoptedSend);
        boot.readOnly = false;
        boot.removeAttribute('aria-busy');
        setBootSendQueuedStatus(boot, false);
        removeBootQueuedStatus(boot.ownerDocument);
      };
      boot.addEventListener('keydown', cancelAdoptedSend);
      boot.ownerDocument.addEventListener('keydown', cancelAdoptedSend);
      // Sent as the composer's own Enter would, once boot is over and the prompt takes input; not if the reader moved
      // on, cancelled with Escape, or the thread has started running meanwhile.
      const send = (): void => {
        if (cancelled) return;
        unlock();
        const currentSessionId = boot.dataset.sessionId;
        if (boot.isConnected && host.prompt() === boot && boot.value.trim() && currentSessionId && host.fresh(currentSessionId)) host.submit();
      };
      const abort = (): void => { if (!cancelled) unlock(); };
      const afterBoot = (): void => { if (!cancelled) whenEnabled(boot, send, abort); };
      const booting = host.booted();
      if (booting) void booting.then(afterBoot, afterBoot); else afterBoot();
    } else {
      removeBootQueuedStatus(boot.ownerDocument);
    }
    return text;
  }
  function settle(): void {
    if (!field) return;
    const pending = host.pending();
    if (pending) { void pending.then(settle, settle); return; }
    const composing = launchComposition();
    if (composing) { void composing.then(settle); return; }
    if (reserved) {
      reserved = false;
      destination = undefined;
      // Creation ended without a composer taking the launch field. Recover the text as a draft.
      sendQueued = false;
      host.redraw();
    }
    drop();
  }
  function drop(): void {
    const boot = field;
    if (!boot) return;
    field = undefined;
    if (activeBootPrompt === api) activeBootPrompt = undefined;
    release(boot);
    if (boot.value) carried = boot.value;
    else finishLaunch();
    sendQueued = false;
    setBootSendQueuedStatus(boot, false);
    removeBootQueuedStatus(boot.ownerDocument);
    document.getElementById('boot-composer')?.remove();
    boot.closest('.composer')?.remove();
  }
  const api: BootPrompt = {
    reserve: () => {
      if (!field) return;
      reserved = true;
      field.focus({ preventScroll: true });
    },
    bind: id => { if (reserved) destination = id; },
    moveDraft: (from, to) => { if (launchDraftId === from) launchDraftId = to; },
    keepFor, readCaret, park, adopt, settle, drop,
  };
  if (field) activeBootPrompt = api;
  return api;
}
