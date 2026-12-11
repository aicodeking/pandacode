/* Blurring the idle prompt stops WebKit's caret animator. Keep its selection and focus styling, and restore
 * native focus in the capture phase so the first key's default action still reaches the editor. */
export type CaretPark = 'idle' | 'away';

const IDLE_PARK_MS = 2_000;

export interface CaretParkHost {
  /** The composer prompt, if one is drawn. */
  prompt(): HTMLTextAreaElement | null;
  /** Inactivity before an empty prompt parks. */
  idleMs?: number;
  /** A dialog, menu or popover owns the keyboard: nothing parks, and nothing is routed to the prompt. */
  ownedElsewhere(): boolean;
  /** The app's own voice dictation holds a capture for the open thread. */
  dictating(): boolean;
  /** A typed key or paste resumed the prompt: it counts as a keystroke in it. */
  typed(): void;
  /** Lets attachments take a paste first (true when they did). */
  pasteAttachments(event: ClipboardEvent): boolean;
  /** The prompt lost focus: write its draft now. */
  flushDraft(): void;
}

export interface CaretParkControl {
  /** The parked reason, or undefined while not parked. */
  parked(): CaretPark | undefined;
  /** Recheck the idle deadline after a programmatic prompt edit. */
  schedule(): void;
  /** Ends a park without taking focus (a thread switch, a dialog opening). */
  unpark(): void;
  /** The element a key was meant for: the prompt for a key that took it back from a park, else the event's target. */
  keyTarget(event: Event): EventTarget | null;
}

type Selection = { start: number; end: number; direction: 'forward' | 'backward' | 'none' };
type Parked = { reason: CaretPark; field: HTMLTextAreaElement; marker: Element; session: string | undefined; selection: Selection };

const caretTyped = (event: KeyboardEvent): boolean => !event.metaKey && !event.ctrlKey && (event.key.length === 1 || event.key === 'Dead' || event.key === 'Enter' || event.key === 'Backspace');
const caretPasted = (event: KeyboardEvent): boolean => (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.code === 'KeyV';
const caretEmoji = (event: KeyboardEvent): boolean => event.ctrlKey && event.metaKey && event.code === 'Space';
const composerRegion = (element: EventTarget | null): boolean => element instanceof Element && (element.id === 'composer' || element.id === 'composer-area');
const pageFocused = (): boolean => {
  const active = document.activeElement;
  return !active || active === document.body || active === document.documentElement;
};

export function installCaretPark(host: CaretParkHost): CaretParkControl {
  let park: Parked | undefined, pendingInput: InputEvent | undefined, pendingInputFrame = 0;
  let idleTimer: number | undefined, postKeyTimer: number | undefined, parkingNow = false;
  let composing = false, composingTarget: Node | null = null;
  /** Keys that took the keyboard back for the prompt: page handlers treat them as aimed at it. */
  const resumedKeys = new WeakSet<Event>();

  function clearPendingInput(): void {
    pendingInput = undefined;
    if (pendingInputFrame) {
      cancelAnimationFrame(pendingInputFrame);
      pendingInputFrame = 0;
    }
  }
  function clearComposing(): void {
    composing = false;
    composingTarget = null;
  }

  /** Text is being entered without discrete keys, or the prompt drives a popup: the caret must not park. */
  function entryActive(prompt: HTMLTextAreaElement): boolean {
    if (composing && composingTarget && !composingTarget.isConnected) clearComposing();
    const editing = pendingInput && !pendingInput.defaultPrevented
      && (pendingInputFrame !== 0 || pendingInput.eventPhase !== Event.NONE);
    return composing || editing || host.dictating() || host.ownedElsewhere()
      || prompt.getAttribute('aria-expanded') === 'true' || prompt.hasAttribute('aria-activedescendant');
  }
  function stopIdleTimer(): void {
    if (idleTimer !== undefined) window.clearTimeout(idleTimer);
    if (postKeyTimer !== undefined) window.clearTimeout(postKeyTimer);
    idleTimer = undefined;
    postKeyTimer = undefined;
  }
  function resetIdleTimer(): void {
    stopIdleTimer();
    const prompt = host.prompt();
    if (!prompt || document.activeElement !== prompt || prompt.value.length !== 0 || document.hidden) return;
    idleTimer = window.setTimeout(() => {
      idleTimer = undefined;
      if (document.hidden || !document.hasFocus() || parkCaret('idle')) return;
      const prompt = host.prompt();
      if (prompt && document.activeElement === prompt && prompt.value.length === 0 && !park) resetIdleTimer();
    }, host.idleMs ?? IDLE_PARK_MS);
  }
  function resetAfterKey(event: KeyboardEvent): void {
    resetIdleTimer();
    const prompt = host.prompt();
    if (!prompt || document.activeElement !== prompt || prompt.value.length === 0) return;
    const { key, metaKey, ctrlKey } = event;
    if (key !== 'Enter' && key !== 'Backspace' && key !== 'Delete' && key !== 'Escape' && !metaKey && !ctrlKey) return;
    // A command can clear the prompt after dispatch without emitting input.
    const timer = postKeyTimer = window.setTimeout(resetIdleTimer, 50);
    queueMicrotask(() => {
      // Leave the fallback armed if the handler hasn't cleared the text yet.
      if (postKeyTimer === timer && prompt.value.length === 0) resetIdleTimer();
    });
  }
  function parkCaret(reason: CaretPark): boolean {
    const prompt = host.prompt();
    if (!prompt || document.activeElement !== prompt || (reason === 'idle' && prompt.value.length !== 0) || entryActive(prompt)) return false;
    const selection = { start: prompt.selectionStart, end: prompt.selectionEnd, direction: prompt.selectionDirection ?? 'none' } as const;
    const marker = prompt.closest('.composer-box') ?? prompt;
    park = { reason, field: prompt, marker, session: prompt.dataset.sessionId, selection };
    // Test readiness hook read by caret-focus and streaming-surfaces specs to observe the parked state.
    prompt.dataset.idleReady = '1';
    prompt.dataset.caretPark = reason;
    marker.classList.add('is-idle-parked');
    parkingNow = true;
    try { prompt.blur(); }
    finally { parkingNow = false; }
    return true;
  }
  function unparkCaret(): void {
    stopIdleTimer();
    if (!park) return;
    park.marker.classList.remove('is-idle-parked');
    delete park.field.dataset.idleReady;
    delete park.field.dataset.caretPark;
    park = undefined;
  }
  /** The saved caret, when `prompt` is the field that was parked, for the same thread. */
  function restoreSelection(prompt: HTMLTextAreaElement, parked: Parked): void {
    if (parked.field !== prompt || parked.session !== prompt.dataset.sessionId) return;
    const { start, end, direction } = parked.selection, length = prompt.value.length;
    prompt.setSelectionRange(Math.min(start, length), Math.min(end, length), direction);
  }
  /** Gives a parked prompt the keyboard back; false when it cannot take it (gone, disabled, or something else owns keys). */
  function resume(): boolean {
    const prompt = host.prompt(), parked = park;
    const active = document.activeElement;
    const canFocus = pageFocused() || active === prompt || composerRegion(active);
    if (!parked || !prompt || prompt.disabled || host.ownedElsewhere() || !canFocus) { unparkCaret(); return false; }
    unparkCaret(); prompt.focus({ preventScroll: true });
    if (document.activeElement !== prompt) return false;
    restoreSelection(prompt, parked);
    return true;
  }
  function resumeEntry(event: Event): boolean {
    return Boolean(park && document.hasFocus() && (event.target === park.field || pageFocused()) && resume());
  }

  document.addEventListener('keydown', event => {
    if (!park) { resetAfterKey(event); return; }
    if (/^(Meta|Control|Alt|Shift|CapsLock)$/.test(event.key)) return;
    if ((event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.code === 'KeyN') return;
    // A key aimed at another focused element is that element's (resume() then only ends the park).
    if (event.defaultPrevented || !resume()) return;
    resumedKeys.add(event);
    if (caretTyped(event) || caretPasted(event) || caretEmoji(event)) host.typed();
    // A plain character typed into the prompt is no page shortcut (/ filters): it only types.
    if (caretTyped(event) && event.key.length === 1) event.stopPropagation();
  }, true);
  document.addEventListener('keyup', event => {
    if (!park) resetAfterKey(event);
  }, true);
  document.addEventListener('paste', event => {
    if (!park || !resume()) return;
    // Pasted from the Edit menu with nothing focused: what the prompt's own paste would do, done here.
    if (host.pasteAttachments(event) || event.defaultPrevented) return;
    const text = event.clipboardData?.getData('text/plain') ?? '';
    if (!text) return;
    event.preventDefault();
    if (!document.execCommand('insertText', false, text)) {
      const prompt = host.prompt()!;
      prompt.setRangeText(text, prompt.selectionStart, prompt.selectionEnd, 'end');
      prompt.dispatchEvent(new Event('input', { bubbles: true }));
    }
  }, true);
  // Text that arrives with no key (an input method, the emoji viewer) while parked: the prompt takes it back.
  document.addEventListener('beforeinput', event => {
    const awake = !park;
    resumeEntry(event);
    resetIdleTimer();
    clearPendingInput();
    pendingInput = event;
    // Native text insertion and backspace in an awake editor finish in the same edit. Guard the dispatch
    // itself, then let input clear it. A canceled or no-op edit stops guarding when dispatch ends.
    if (awake && event.isTrusted && event.cancelable && !event.isComposing && !composing
      && (event.inputType === 'insertText' || event.inputType === 'deleteContentBackward')) return;
    // Other edits keep the next-frame fallback in case no matching input arrives.
    if (typeof requestAnimationFrame === 'function') {
      pendingInputFrame = requestAnimationFrame(() => {
        pendingInputFrame = 0;
        if (pendingInput === event) pendingInput = undefined;
      });
    }
  }, true);
  document.addEventListener('input', event => {
    resumeEntry(event);
    clearPendingInput();
    resetIdleTimer();
  }, true);
  document.addEventListener('compositionstart', event => {
    const resumed = resumeEntry(event);
    composing = true;
    const target = resumed ? host.prompt() : event.composedPath()[0] ?? event.target;
    composingTarget = target instanceof Node ? target : null;
    resetIdleTimer();
  }, true);
  document.addEventListener('compositionend', () => {
    clearComposing();
    clearPendingInput();
    resetIdleTimer();
  }, true);
  const clearComposingOnBlur = (event: Event): void => {
    if (!composing) return;
    const target = event.composedPath?.()[0] ?? event.target;
    if (!composingTarget || target === composingTarget || event.target === composingTarget) clearComposing();
  };
  document.addEventListener('blur', clearComposingOnBlur, true);
  document.addEventListener('pointerdown', event => {
    if (!park) { resetIdleTimer(); return; }
    const target = event.target;
    if (target === park.field) return; // Native textarea focus and pointer selection follow.
    if (event.button === 0 && target instanceof Element && target.closest('#composer, #composer-area')) {
      const control = target.closest('button, input, select, textarea, a[href], summary, label, [contenteditable], [role="button"], [tabindex]');
      if ((!control || composerRegion(control)) && resume()) {
        // The region has no native focus action. Keep the focus just restored to the prompt.
        event.preventDefault();
        return;
      }
    }
    unparkCaret();
  }, true);
  document.addEventListener('focusin', event => {
    if (park && composerRegion(event.target)) resume();
    else if (park) {
      const parked = park, prompt = host.prompt();
      unparkCaret();
      if (prompt && event.target === prompt) restoreSelection(prompt, parked);
    }
    resetIdleTimer();
  }, true);
  document.addEventListener('focusout', event => {
    clearComposingOnBlur(event);
    const prompt = host.prompt();
    if (!prompt || event.target !== prompt) return;
    stopIdleTimer();
    if (!parkingNow || prompt.value.length !== 0) host.flushDraft();
  }, true);
  document.addEventListener('selectionchange', () => {
    // Native selection notifications can arrive before the deferred clear.
    if (postKeyTimer === undefined) resetIdleTimer();
  }, true);
  window.addEventListener('focus', () => {
    if (park?.reason === 'away') resume();
    else resetIdleTimer();
  });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      stopIdleTimer();
      if (park) {
        park.reason = 'away';
        park.field.dataset.caretPark = 'away';
      } else parkCaret('away');
    } else if (park?.reason === 'away' && document.hasFocus()) resume();
    else resetIdleTimer();
  });
  resetIdleTimer();

  return {
    parked: () => park?.reason,
    schedule: resetIdleTimer,
    unpark: unparkCaret,
    keyTarget: event => resumedKeys.has(event) ? host.prompt() : event.target,
  };
}
