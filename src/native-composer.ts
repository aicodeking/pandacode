import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { activationRect, bindsPendingDraft, canActivate, describePrompt, fadeMs, GATE_ATTRIBUTES, GATE_CONTAINERS, moveFocus, pageHost, PENDING_DRAFT_PREFIX,
  popupOpen, settledStyle, submittedClear, SURFACE_ATTRIBUTES, webSnapshot, type Action, type Blur, type Change, type Editor, type Hidden, type Host,
  type NativeComposerSync, type NativeSnapshot, type SentMerge, type Style, type Submission, type SyncResult, type TabDirection, type Undo } from './native-composer-style.ts';
import { detachMerge, editsFirst, LATE_KEY_MS, mergeHandoff, placeLateKey, removeSubmittedText, shiftLate, spliceSnapshot, textEdit, type Snapshot } from './native-composer-merge.ts';

export { canActivate, opaqueBackground, parseCssColor, type NativeComposerSync } from './native-composer-style.ts';
type Ipc = { invoke: typeof invoke; listen: typeof listen };

const IDLE_PARK_MS = 2_000;
/** A rebase base whose AppKit revision is unknown: the sync omits baseRev, so AppKit replies with its text. */
const UNKNOWN_REV = -1;
let mergeSequence = 0;

export async function installNativeComposer(host: Host, preview: boolean, ipc: Ipc = { invoke, listen }) {
  if (preview || !/Mac/i.test(navigator.platform)) return;
  const tauri = (window as Window & { __TAURI_INTERNALS__?: Partial<{ invoke: typeof invoke; transformCallback: unknown }> }).__TAURI_INTERNALS__;
  if (typeof tauri?.invoke !== 'function' || typeof tauri.transformCallback !== 'function'
    || typeof window.__TAURI_EVENT_PLUGIN_INTERNALS__?.unregisterListener !== 'function') return;
  const forcedColors = matchMedia('(forced-colors: active)');
  if (forcedColors.matches) return;
  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)'), settledAppearance = settledStyle(reducedMotion);

  let editor: Editor | undefined, paused: HTMLTextAreaElement | null = null;
  let pausedSession: string | undefined, deferredSession: string | undefined;
  let webComposition: HTMLTextAreaElement | undefined, compositionEnded = 0;
  let cachedAppearance: Style | undefined, mirroring = false, pendingWebInput: Event | undefined;
  let nativeDraft: { prompt: HTMLTextAreaElement; session: string | undefined } | undefined;
  let undoDraft: { prompt: HTMLTextAreaElement; session: string | undefined } | undefined;
  let undoRequest: { prompt: HTMLTextAreaElement; session: string | undefined; direction: Undo } | undefined;
  let pendingDetach: { entry: Editor; native: NativeSnapshot; session: string | undefined; atHide?: Snapshot } | undefined;
  let lastSubmission: { prompt: HTMLTextAreaElement; session: string | undefined; rev: number } | undefined;
  let popupHandoff: HTMLTextAreaElement | undefined;
  /** A paused editor whose text arrived in a sync reply before its blur. */
  let resignedActivationId: string | undefined;
  let tabHandoff: { prompt: HTMLTextAreaElement; session: string | undefined; pending: TabDirection[] } | undefined;
  let frame = 0, postPaintTimer = 0, idleTimer = 0, lastRev = 0, activationSequence = 0, lateTimer = 0;
  let stopped = false, restoreOnWindowFocus = false;
  let syncing: Promise<void> | undefined, hiding: Promise<void> | undefined;
  const listeners = new AbortController(), signal = listeners.signal;
  const unlisten: Array<() => void> = [];
  const value = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!;
  const resize = new ResizeObserver(() => schedule());
  const descriptionChanges = new MutationObserver(() => schedule());

  function remember(rev: number): boolean {
    if (rev < lastRev) return false;
    lastRev = rev;
    return true;
  }
  function activationMatches(entry: Editor, activation = entry.activation): boolean {
    if (!activation) return true;
    const session = entry.prompt.dataset.sessionId;
    if (bindsPendingDraft(activation.session, session)) activation.session = session;
    return activation.session === session;
  }
  function hasDraftUndo(prompt: HTMLTextAreaElement): boolean {
    if (!undoDraft) return false;
    const session = prompt.dataset.sessionId;
    return undoDraft.session === session && (session !== undefined || undoDraft.prompt === prompt)
      || undoDraft.prompt === prompt && bindsPendingDraft(undoDraft.session, session);
  }
  function noteNativeEdit(entry: Editor, data: Snapshot): void {
    if (entry.mirror !== data.text) undoDraft = { prompt: entry.prompt, session: entry.prompt.dataset.sessionId };
  }
  function sameValueWebEdit(base: string, snap: Snapshot, selected?: Editor['webSelection']): boolean {
    return Boolean(selected?.edited && snap.text === base
      && snap.selectionStart === snap.selectionEnd && snap.selectionStart === selected.end);
  }
  function hasSameValueWebEdit(entry: Editor): boolean {
    const selected = entry.webSelection, { prompt } = entry;
    return Boolean(selected?.edited && prompt.value === entry.mirror
      && prompt.selectionStart === prompt.selectionEnd && prompt.selectionStart === selected.end);
  }
  function withPendingEdit<T extends NativeSnapshot & { composing?: boolean }>(entry: Editor, data: T): T {
    // AppKit flushes a pending edit just before reporting navigation. Until this activation merges it,
    // diff at the typing caret, but keep the latest selection and revision for the write.
    const prior = entry.activation?.native;
    if (!prior?.nativeEdit || prior.composing || data.composing || data.nativeEdit || data.rev < prior.rev
      || data.mergeId !== prior.mergeId || data.text !== prior.text) return data;
    const editCaret = prior.editCaret ?? (prior.selectionStart === prior.selectionEnd ? prior.selectionStart : undefined);
    return editCaret === undefined ? data : { ...data, nativeEdit: true, editCaret };
  }
  function clearSelectionIfMoved(entry: Editor, data: NativeSnapshot): void {
    // A selection-only change can arrive while the WebKit edit is waiting to rebase.
    // AppKit's next key then belongs at its new caret, outside the original replacement.
    if (entry.webSelection && !data.nativeEdit && data.text === entry.mirror
      && (data.selectionStart !== entry.webSelection.start || data.selectionEnd !== entry.webSelection.end)) {
      entry.webSelection = undefined;
    }
  }
  function mirror(entry: Editor, data: NativeSnapshot, notifySelection = false): void {
    const { prompt } = entry;
    const changed = prompt.value !== data.text;
    if (entry.late !== null) {
      // The first mirror moves the textarea caret off WebKit's own: remember it for keys WebKit still delivers.
      const late = entry.late ?? { start: prompt.selectionStart, end: prompt.selectionEnd, next: prompt.selectionEnd };
      const selected = late.start < late.end && prompt.selectionStart === late.start && prompt.selectionEnd === late.end ? late : undefined;
      entry.late = changed || data.nativeEdit
        ? shiftLate(late, textEdit(prompt.value, data, selected, Boolean(data.nativeEdit)))
        : late;
    }
    entry.webSelection = undefined;
    pendingWebInput = undefined;
    if (changed) value.set!.call(prompt, data.text);
    entry.mirror = prompt.value;
    if (prompt.selectionStart !== data.selectionStart || prompt.selectionEnd !== data.selectionEnd) {
      prompt.setSelectionRange(data.selectionStart, data.selectionEnd);
    }
    if (changed || notifySelection) {
      mirroring = true;
      try { host.onInput(prompt, entry.composing, changed); }
      finally { mirroring = false; }
    }
  }
  /** WebKit delivers keys queued before the takeover for a while: until it has gone `LATE_KEY_MS` without one. */
  function holdLateWindow(entry: Editor): void {
    window.clearTimeout(lateTimer);
    lateTimer = window.setTimeout(() => { if (editor === entry) entry.late = null; }, LATE_KEY_MS);
  }
  function change(entry: Editor, data: Change): void {
    if (!activationMatches(entry) || !remember(data.rev)) return;
    data = withPendingEdit(entry, data);
    clearSelectionIfMoved(entry, data);
    entry.native = data;
    if (entry.newTask) { entry.newTask.change = data; schedule(); return; }
    if (entry.activation && !(entry.activation.rebase && data.composing)) { entry.activation.native = data; schedule(); return; }
    if (entry.activation) {
      // Marked text owns AppKit: the page edit waits for the commit and merges then, like any write during IME.
      entry.activation = undefined;
      entry.deferredWrite = true;
    }
    if (entry.forcing) { entry.pendingChange = data; return; }
    const cleared = submittedClear(entry);
    if (!cleared && entry.submission && data.text !== entry.submission.text) entry.submission = undefined;
    const webEdited = hasSameValueWebEdit(entry);
    const written = entry.prompt.value !== entry.mirror || webEdited && (data.text !== entry.mirror || Boolean(data.nativeEdit));
    if (written && !cleared && (entry.composing || data.composing)) entry.deferredWrite = true;
    if (written && !entry.deferredWrite && !cleared) {
      // The page edited the text this change does not include yet: rebase the page edit onto it, never drop it.
      entry.activation = { session: entry.prompt.dataset.sessionId, native: data, rebase: true };
      schedule();
      return;
    }
    noteNativeEdit(entry, data);
    const compositionChanged = entry.composing !== data.composing;
    entry.composing = data.composing;
    if (compositionChanged && data.composing) entry.prompt.dispatchEvent(new Event('compositionstart', { bubbles: true }));
    if (cleared) { entry.pendingChange = data; schedule(); }
    else if (!written) { entry.pageFirst = false; mirror(entry, data, true); }
    else if (!data.composing) {
      const restored = mergeHandoff(entry.mirror, webSnapshot(entry.prompt, data.rev), data, editsFirst(entry), entry.webSelection,
        webEdited, Boolean(data.nativeEdit));
      mirror(entry, restored, true);
      entry.mirror = data.text;
      if (restored.text !== data.text) {
        entry.activation = { session: entry.prompt.dataset.sessionId, native: data };
        schedule();
      }
    }
    if (!data.composing) {
      entry.deferredWrite = false;
      if (compositionChanged) entry.prompt.dispatchEvent(new Event('compositionend', { bubbles: true }));
    }
    resetIdle();
  }
  function resetIdle(): void {
    window.clearTimeout(idleTimer);
    const entry = editor;
    if (!entry?.prompt.dataset.nativeInput || entry.prompt.value || entry.composing || popupOpen(entry.prompt) || entry.newTask || submittedClear(entry)) return;
    idleTimer = window.setTimeout(() => {
      if (editor === entry && !entry.prompt.value && !entry.composing && !popupOpen(entry.prompt)) hide({ park: true });
    }, IDLE_PARK_MS);
  }
  /** AppKit's text at Return plus the page edits it has not taken yet, each once, in typing order. */
  function submittedDraft(entry: Editor, text: string, { rev, mergeId }: Action): Snapshot {
    const current = webSnapshot(entry.prompt, rev), native = entry.native;
    const onto: NativeSnapshot = native?.rev === rev && native.text === text ? native
      : { text, rev, selectionStart: text.length, selectionEnd: text.length };
    const first = editsFirst(entry);
    const sent = entry.activation?.sent;
    if (sent && sent.id === mergeId) {
      // AppKit took the merge in flight, so `text` already has the page edits it carried: rebase only the newer ones.
      const accepted = mergeHandoff(sent.web, current, { ...sent.merged, rev }, first);
      return mergeHandoff(sent.merged.text, accepted, onto, first);
    }
    return submittedClear(entry) ? onto : mergeHandoff(entry.mirror, current, onto, first || Boolean(sent?.first), entry.webSelection,
      sameValueWebEdit(entry.mirror, current, entry.webSelection), Boolean(onto.nativeEdit));
  }
  function detach(entry: Editor, yieldPopup = false): void {
    editor = undefined;
    pendingWebInput = undefined;
    paused = entry.prompt;
    pausedSession = paused.dataset.sessionId;
    clearStalePause(host.prompt());
    delete entry.prompt.dataset.nativeInput;
    entry.box.classList.remove('is-native-focused');
    Reflect.deleteProperty(entry.prompt, 'value');
    resize.disconnect();
    descriptionChanges.disconnect();
    window.clearTimeout(idleTimer);
    if (entry.composing) {
      if (entry.prompt.value !== entry.mirror) entry.deferredWrite = true;
      entry.composing = false;
      entry.prompt.dispatchEvent(new Event('compositionend', { bubbles: true }));
    }
    if (!yieldPopup && popupOpen(entry.prompt)) entry.prompt.dispatchEvent(new Event('blur'));
  }
  function clearStalePause(prompt: HTMLTextAreaElement | null): void {
    if (paused && (!paused.isConnected || paused !== prompt || paused.dataset.sessionId !== pausedSession)) paused = null;
  }
  function cancelPostPaint(): void {
    window.clearTimeout(postPaintTimer);
    postPaintTimer = 0;
  }
  function finishHide(): void {
    hiding = undefined;
    popupHandoff = undefined;
    const handoff = tabHandoff;
    if (!stopped && handoff && host.prompt() === handoff.prompt && handoff.prompt.dataset.sessionId === handoff.session) {
      const forwardTab = handoff.pending.shift();
      if (forwardTab) {
        hiding = ipc.invoke<Hidden>('native_composer_hide', { forwardTab }).then(data => {
          if (!data.tabForwarded && !stopped && host.prompt() === handoff.prompt && handoff.prompt.dataset.sessionId === handoff.session) {
            moveFocus(handoff.prompt, forwardTab === 'backward');
          }
        }).catch(() => stop()).finally(finishHide);
        return;
      }
    } else tabHandoff = undefined;
    schedule();
  }
  function hide({ park = false, forwardTab, yieldPopup = false }: { park?: boolean; forwardTab?: TabDirection; yieldPopup?: boolean } = {}): void {
    cancelPostPaint();
    const entry = editor;
    if (!entry) return;
    const { prompt } = entry, session = entry.activation ? entry.activation.session : prompt.dataset.sessionId;
    const release = park && !prompt.value && !entry.composing && !hasDraftUndo(prompt);
    const activationId = syncing && !prompt.dataset.nativeInput ? entry.activation?.id : undefined;
    const atHide = webSnapshot(prompt, lastRev);
    if (yieldPopup) popupHandoff = prompt;
    if (forwardTab) tabHandoff = { prompt, session, pending: [] };
    detach(entry, yieldPopup);
    const options = forwardTab ? { forwardTab } : release ? { release: true } : {};
    // Cancel a pending takeover now, then wait for both replies before applying the hide snapshot.
    const hidden = activationId
      ? Promise.all([syncing, ipc.invoke<Hidden>('native_composer_hide', { ...options, activationId })]).then(([, data]) => data)
      : Promise.resolve(syncing).then(() => ipc.invoke<Hidden>('native_composer_hide', options));
    hiding = hidden.then(data => {
      if (remember(data.rev)) {
        if (entry.newTask) finishNewTaskDetach(entry.newTask, data);
        else if (!entry.activation || entry.activation.native) finishDetach(entry, data, session, atHide);
      }
      if (yieldPopup && popupHandoff === prompt && !stopped && host.prompt() === prompt && prompt.dataset.sessionId === session) {
        if (paused === prompt) paused = null;
        if ((document.activeElement === prompt || document.activeElement === document.body) && document.hasFocus()
          && prompt.isConnected && !prompt.disabled && !host.ownedElsewhere() && !host.dictating()) prompt.focus({ preventScroll: true });
      }
      if (park && !prompt.value && webComposition !== prompt && host.prompt() === prompt && canActivate(prompt, host, forcedColors)) {
        prompt.focus({ preventScroll: true });
        host.park();
      }
      if (forwardTab && !data.tabForwarded && !stopped && host.prompt() === prompt && prompt.dataset.sessionId === session
        && document.activeElement === prompt) moveFocus(prompt, forwardTab === 'backward');
    }).catch(() => stop()).finally(finishHide);
  }
  function finishDetach(entry: Editor, native: NativeSnapshot, session: string | undefined, atHide?: Snapshot): void {
    const { prompt, mirror: base, activation } = entry;
    const current = prompt.dataset.sessionId;
    if (current !== session && !bindsPendingDraft(session, current)) return;
    if (webComposition === prompt) { pendingDetach = { entry, native, session: current, atHide }; return; }
    if (activation?.keepDraftSelection && !native.text) return;
    const web = webSnapshot(prompt, native.rev);
    const cleared = submittedClear(entry);
    if (cleared) {
      const pending = cleared.pendingMerge;
      const submitted = pending && pending.id === native.mergeId ? pending.merged : cleared;
      mirror(entry, mergeHandoff('', removeSubmittedText(submitted, native), web));
      return;
    }
    noteNativeEdit(entry, native);
    native = withPendingEdit(entry, native);
    const sent = activation?.sent, accepted = sent && sent.id === native.mergeId;
    const selected = accepted ? undefined : entry.webSelection;
    const webEdited = sameValueWebEdit(base, atHide ?? web, selected);
    mirror(entry, detachMerge(accepted ? sent.web : base, native, web, atHide,
      editsFirst(entry, activation) || (!accepted && Boolean(sent?.first)), Boolean(activation || entry.deferredWrite),
      selected, webEdited, Boolean(native.nativeEdit)));
  }
  function stop(): void {
    if (stopped) return;
    stopped = true;
    invalidateStyle();
    if (editor) detach(editor);
    paused = null;
    listeners.abort();
    mutations.disconnect();
    window.cancelAnimationFrame(frame);
    window.clearTimeout(lateTimer);
    cancelPostPaint();
    for (const remove of unlisten) void Promise.resolve().then(remove).catch(() => undefined);
  }
  function finishNewTask(entry: Editor): void {
    const task = entry.newTask;
    if (!task) return;
    entry.newTask = undefined;
    // AppKit clears its editor before emitting Cmd+N. Keep the old web draft while the new one opens.
    if (entry.prompt.dataset.sessionId === task.session) entry.geometry = undefined;
    else {
      entry.mirror = '';
      if (task.submit) {
        const submitted = task.change?.rev === task.submit.rev ? task.change
          : { ...task.submit, selectionStart: task.submit.text.length, selectionEnd: task.submit.text.length };
        const draft = mergeHandoff('', webSnapshot(entry.prompt, submitted.rev), submitted);
        mirror(entry, draft);
        entry.mirror = submitted.text;
        submit(entry, task.submit, task.submit.steer);
        if (task.change && task.change.rev > submitted.rev) change(entry, task.change);
      } else if (entry.prompt.value) {
        const native = task.change ?? { text: '', selectionStart: 0, selectionEnd: 0, rev: task.rev, composing: false };
        entry.activation = { session: entry.prompt.dataset.sessionId, native, keepDraftSelection: true };
      } else if (task.change) change(entry, task.change);
    }
    schedule(); resetIdle();
  }
  function submit(entry: Editor, submitted: Submission, steer: boolean, pendingMerge?: SentMerge): void {
    const session = entry.prompt.dataset.sessionId;
    lastSubmission = { prompt: entry.prompt, session, rev: submitted.rev };
    entry.submission = { ...submitted, session, pendingMerge };
    host.submit(steer);
  }
  function finishNewTaskDetach(task: NonNullable<Editor['newTask']>, native: Snapshot): void {
    const fresh = host.prompt();
    if (!native.text || !fresh || fresh.dataset.sessionId === task.session || document.activeElement !== fresh) return;
    const merged = mergeHandoff('', webSnapshot(fresh, native.rev), native);
    fresh.value = merged.text;
    fresh.setSelectionRange(merged.selectionStart, merged.selectionEnd);
    host.onInput(fresh, false, true);
  }
  function attach(prompt: HTMLTextAreaElement, previous?: Editor): Editor {
    tabHandoff = undefined;
    resignedActivationId = undefined;
    restoreOnWindowFocus = false;
    const box = prompt.closest('.composer-box, .composer') ?? prompt;
    // Programmatic replacements do not emit input. Watch this prompt only while it is bridged.
    Object.defineProperty(prompt, 'value', { configurable: true, get: value.get, set(text: string) {
      const entry = editor, old = value.get!.call(prompt);
      const submission = entry?.submission;
      const session = prompt.dataset.sessionId;
      if (entry?.webSelection && text !== old) { entry.webSelection = undefined; pendingWebInput = undefined; }
      // A write that only appends to the draft (a quote, a report) is inserted text, after AppKit's unmirrored keys. Any
      // other (a restore, a replacement), or any while the takeover is open, came first (see `editsFirst`).
      if (entry?.prompt === prompt && text !== old && !(old.trim() && text.startsWith(old) && !entry.activation?.id)) entry.pageFirst = true;
      if (entry && submission && !text && (submission.session === session || bindsPendingDraft(submission.session, session))) {
        submission.cleared = true;
        entry.activation = undefined;
        schedule();
      }
      value.set!.call(prompt, text);
      if (editor?.mirror !== prompt.value) { schedule(); resetIdle(); }
    } });
    resize.observe(prompt);
    if (box !== prompt) resize.observe(box);
    box.classList.add('is-native-focused');
    if (previous) prompt.dataset.nativeInput = '1';
    const activationId = previous?.activationId ?? `${performance.timeOrigin}:${++activationSequence}`;
    const activation = previous ? undefined : { session: prompt.dataset.sessionId, id: activationId };
    // A prompt AppKit owned from the start has no WebKit caret to put late keys at.
    return { prompt, box, mirror: prompt.value, composing: false, forcing: false, activationId, activation, late: previous ? null : undefined };
  }
  function sync(): void {
    frame = 0;
    const prompt = host.prompt();
    clearStalePause(prompt);
    if (stopped || hiding || syncing) return;
    if (pendingDetach && webComposition !== pendingDetach.entry.prompt) {
      const { entry, native, session, atHide } = pendingDetach;
      pendingDetach = undefined;
      finishDetach(entry, native, session, atHide);
    }
    if (!prompt || (editor && editor.prompt !== prompt && !editor.newTask)) { hide(); return; }
    if (popupOpen(prompt)) { if (editor) gate(); return; }
    if (webComposition === prompt) return;
    if (!editor && (paused === prompt || document.activeElement !== prompt)) return;
    const session = prompt.dataset.sessionId;
    if (!editor && session?.startsWith(PENDING_DRAFT_PREFIX) && session !== deferredSession) {
      deferredSession = session;
      // Let WebKit paint and receive input before reading layout or handing focus to AppKit.
      postPaintTimer = window.setTimeout(() => {
        postPaintTimer = 0;
        const currentSession = prompt.dataset.sessionId;
        if (host.prompt() !== prompt || (currentSession !== session && currentSession?.startsWith(PENDING_DRAFT_PREFIX))) schedule();
        else sync();
      }, 0);
      return;
    }
    const bounds = activationRect(prompt, host, forcedColors);
    if (!bounds) { hide(); return; }
    if (editor && editor.prompt !== prompt) {
      // AppKit still owns this editor. Move the web mirror to the new draft without interrupting native typing.
      const previous = editor;
      detach(previous);
      editor = attach(prompt, previous);
      editor.newTask = previous.newTask;
    }
    const entry = editor ??= attach(prompt);
    if (!activationMatches(entry)) { hide(); return; }
    if (entry.newTask) {
      const task = entry.newTask;
      if (task.session === session || (task.submit && !task.finished && !session?.startsWith(PENDING_DRAFT_PREFIX))) return;
      finishNewTask(entry);
      if (editor !== entry || host.prompt() !== prompt || prompt.dataset.sessionId !== session) { schedule(); return; }
    }
    const { x, y, width, height } = bounds;
    const root = getComputedStyle(document.documentElement);
    const description = describePrompt(prompt, entry.descriptionNodes, descriptionChanges);
    entry.descriptionNodes = description.nodes;
    const layout: Partial<NativeComposerSync> = { rect: { x, y, width, height }, zoom: parseFloat(root.getPropertyValue('--page-zoom')) || 1,
      placeholder: prompt.placeholder, accessibilityHelp: description.text, editable: true, popupOpen: false };
    const appearance = entry.appearance ??= (cachedAppearance ??= settledAppearance(prompt));
    const geometry = JSON.stringify({ ...layout, appearance }), initial = entry.geometry === undefined;
    if (!entry.activation && !initial && !entry.composing && prompt.value !== entry.mirror && !submittedClear(entry)) {
      // A page edit (a key WebKit accepted before the takeover, an inserted name, a programmatic write) is based on
      // the mirror. Forcing it would erase AppKit keys typed since, so rebase it onto AppKit's text like a takeover.
      const end = entry.mirror.length;
      // The mirror already includes this revision's edits. Only its live selection and revision still apply.
      const native = entry.native?.text === entry.mirror ? { ...entry.native, nativeEdit: false, editCaret: undefined }
        : { text: entry.mirror, selectionStart: end, selectionEnd: end, rev: UNKNOWN_REV, composing: false };
      entry.activation = { session, native, rebase: true };
    }
    const activation = entry.activation, native = activation?.native;
    if (native?.composing) return;
    const web = webSnapshot(prompt, lastRev);
    const merged = native && (activation?.keepDraftSelection && !native.text ? web
      : mergeHandoff(entry.mirror, web, native, editsFirst(entry, activation), entry.webSelection,
        sameValueWebEdit(entry.mirror, web, entry.webSelection), Boolean(native.nativeEdit)));
    const submitted = submittedClear(entry);
    if (submitted && entry.composing) return;
    const requested = submitted ? { text: '', selectionStart: 0, selectionEnd: 0 } : merged ?? web;
    if (nativeDraft?.prompt === prompt && bindsPendingDraft(nativeDraft.session, session)) {
      nativeDraft.session = session;
      if (undoDraft?.prompt === prompt) undoDraft.session = session;
    }
    const resetUndo = nativeDraft?.session !== session;
    const undo = undoRequest?.prompt === prompt && undoRequest.session === session ? undoRequest.direction : undefined;
    const forceText = Boolean(submitted);
    if (!merged && !forceText && !undo && !resetUndo && entry.geometry === geometry) return;
    entry.geometry = geometry;
    const sendWebText = !merged && !entry.composing && (initial || forceText);
    entry.forcing = sendWebText && !activation;
    if (sendWebText && activation) entry.mirror = web.text;
    // Page edits made while this text is in flight are the only ones left once AppKit accepts it.
    const sentFirst = entry.pageFirst;
    const mergeFirst = editsFirst(entry, activation);
    if (sendWebText || merged) entry.pageFirst = false;
    const baseRev = native ? native.rev : lastRev;
    const state: NativeComposerSync = { active: true, ...layout, ...(baseRev === UNKNOWN_REV ? {} : { baseRev }) };
    if (activation?.id && !prompt.dataset.nativeInput) state.activationId = activation.id;
    state.style = appearance; // IPC field name for AppKit appearance.
    const fade = fadeMs(reducedMotion);
    if (fade !== undefined) state.fadeMs = fade;
    if (sendWebText || merged) {
      const { text, selectionStart, selectionEnd } = requested;
      Object.assign(state, { text, selectionStart, selectionEnd });
    }
    if (forceText) state.forceText = true;
    if (submitted) Object.assign(state, { expectedRev: submitted.rev, submittedText: submitted.text });
    if (resetUndo || submitted) state.resetUndo = true;
    if (undo) state.undo = undo;
    undoRequest = undefined;
    let sent: SentMerge | undefined;
    if (activation && merged) {
      sent = activation.sent = { id: ++mergeSequence, baseRev, web: web.text, merged, first: mergeFirst };
      state.mergeId = sent.id;
    }
    const endedAtRequest = compositionEnded;
    let retryActivation = false;
    let reconcileActivation = false;
    syncing = ipc.invoke<SyncResult>('native_composer_sync', { state }).then(result => {
      if (activation && activation.sent === sent) activation.sent = undefined;
      remember(result.rev);
      entry.forcing = false;
      if (!result.active || result.conflict) entry.pageFirst ||= sentFirst;
      const sentText = result.active && (sendWebText || merged)
        ? { text: requested.text, selectionStart: requested.selectionStart, selectionEnd: requested.selectionEnd, rev: result.rev, mergeId: sent?.id, composing: false } : undefined;
      const reported = result.conflict ?? result.snapshot;
      const snapshot = reported && withPendingEdit(entry, reported);
      const known = snapshot ?? sentText;
      if (known && known.rev >= (entry.native?.rev ?? UNKNOWN_REV)) entry.native = known;
      const conflict = sendWebText && !activation ? result.conflict : undefined;
      const sameActivation = activationMatches(entry, activation);
      if (result.active && !result.conflict && sameActivation) {
        const boundSession = activation ? activation.session : session;
        nativeDraft = { prompt, session: boundSession };
        if (resetUndo && undoDraft?.session !== boundSession) undoDraft = undefined;
        const afterReturn = entry.submission;
        if (sent && afterReturn?.pendingMerge === sent) {
          // Return sent the page edits before AppKit accepted them. Clear the committed copy too.
          afterReturn.text = sent.merged.text;
          afterReturn.rev = result.rev;
          afterReturn.pendingMerge = undefined;
        }
        if (submitted && entry.submission === submitted) {
          entry.submission = undefined;
          if (hasDraftUndo(prompt)) undoDraft = undefined;
        }
      }
      if (sendWebText && !activation && !conflict) entry.mirror = requested.text;
      if (conflict?.composing) entry.deferredWrite = true;
      const attached = editor === entry;
      if (!result.active) {
        if (attached) {
          const wasMirroring = Boolean(prompt.dataset.nativeInput);
          detach(entry);
          if (wasMirroring && result.snapshot && entry.native) {
            // AppKit resigned before this update and its blur may still be queued: fold its final keys in now, once.
            // A refused activation (never mirrored) is skipped: its snapshot may be another thread's text.
            resignedActivationId = entry.activationId;
            finishDetach(entry, entry.native, entry.activation ? entry.activation.session : session);
          }
          retryActivation = Boolean(result.composing && compositionEnded !== endedAtRequest);
          if (retryActivation) paused = null;
        }
        return;
      }
      if (attached && !sameActivation) { hide(); return; }
      const relinquish = attached && activation && webComposition === prompt;
      const canMirror = attached && !relinquish;
      if (canMirror && !prompt.dataset.nativeInput) { prompt.dataset.nativeInput = '1'; holdLateWindow(entry); resetIdle(); }
      // Retain the common base until AppKit accepts the reconciliation at the expected revision.
      if (activation && entry.activation === activation) {
        const inFlight = activation.native;
        if (merged && !result.conflict) {
          const committed = { text: merged.text, selectionStart: merged.selectionStart, selectionEnd: merged.selectionEnd, rev: result.rev, mergeId: sent?.id, composing: false };
          const latest = inFlight && inFlight.rev > result.rev ? inFlight : committed;
          if (canMirror && prompt.value !== web.text) {
            // Page edits made during the flight meet the AppKit keys in `committed` (see `editsFirst`).
            mirror(entry, mergeHandoff(web.text, webSnapshot(prompt, latest.rev), committed, editsFirst(entry, activation)));
            entry.mirror = committed.text;
            activation.native = latest;
          } else {
            entry.webSelection = undefined;
            pendingWebInput = undefined;
            entry.activation = undefined;
            entry.mirror = web.text;
            if (canMirror) change(entry, latest);
          }
        } else {
          const latest = inFlight && inFlight.rev >= result.rev ? inFlight : snapshot;
          if (latest) clearSelectionIfMoved(entry, latest);
          activation.native = latest ?? { ...web, rev: result.rev, composing: false };
          const sameValueEdit = Boolean(latest && hasSameValueWebEdit(entry) && (latest.text !== entry.mirror || latest.nativeEdit));
          if (canMirror && prompt.value === entry.mirror && !sameValueEdit) {
            entry.activation = undefined;
            if (latest) change(entry, latest);
          } else if (canMirror && activation.rebase && latest?.composing) change(entry, latest);
        }
        reconcileActivation = canMirror && (prompt.value !== entry.mirror || Boolean(merged && result.conflict)
          || Boolean(activation.native && hasSameValueWebEdit(entry) && (activation.native.text !== entry.mirror || activation.native.nativeEdit)));
      }
      if (!attached) return;
      if (relinquish) { hide(); return; }
      const pending = entry.pendingChange;
      entry.pendingChange = undefined;
      const response = conflict ?? result.snapshot;
      const latest = pending && (!response || pending.rev > response.rev || pending.rev === conflict?.rev) ? pending : response;
      if (latest) {
        if (submitted && !conflict && prompt.value !== requested.text && !latest.composing && latest.rev >= result.rev) {
          entry.activation = { session: prompt.dataset.sessionId, native: latest };
          schedule();
        } else change(entry, latest);
      }
      if (submitted && !conflict) resetIdle();
    }).catch(() => { if (editor === entry) hide(); stop(); }).finally(() => {
      syncing = undefined;
      if (editor === entry && activation && entry.activation === activation
        && reconcileActivation && !retryActivation && !activation.flushed && !activation.native?.composing) {
        // Flush once before paint. Further conflicts retry on the frame scheduler.
        activation.flushed = true;
        queueMicrotask(() => {
          if (stopped || hiding || syncing || editor !== entry || entry.activation !== activation) return;
          window.cancelAnimationFrame(frame);
          sync();
        });
      } else if (editor === entry || retryActivation) schedule();
    });
  }
  function schedule(): void {
    if (!stopped && !frame && !postPaintTimer) frame = window.requestAnimationFrame(sync);
  }
  function invalidateStyle(): void {
    cachedAppearance = undefined;
    if (editor) { editor.appearance = undefined; schedule(); }
  }
  function gate(): void {
    const prompt = host.prompt();
    clearStalePause(prompt);
    if (postPaintTimer) {
      const session = prompt?.dataset.sessionId;
      if (document.activeElement !== prompt || (prompt && popupOpen(prompt))) cancelPostPaint();
      else if (session && !session.startsWith(PENDING_DRAFT_PREFIX)) {
        cancelPostPaint();
        sync();
        return;
      }
    }
    if (editor && (document.hidden || forcedColors.matches || host.dictating() || host.ownedElsewhere()
      || (prompt === editor.prompt ? prompt.disabled || prompt.readOnly || prompt.dataset.caretPark || prompt.closest('[hidden], [inert]')
        || !activationMatches(editor)
        : !editor.newTask || !prompt || popupOpen(prompt)))) hide();
    else if (editor && prompt === editor.prompt && popupOpen(prompt)) hide({ yieldPopup: document.activeElement === prompt });
    if (editor || (!hiding && prompt && prompt !== paused && document.activeElement === prompt && !popupOpen(prompt))) schedule();
  }
  const mutations = new MutationObserver(records => {
    if (records.some(record => record.target === document.documentElement)) invalidateStyle();
    gate();
  });

  try {
    unlisten.push(await ipc.listen<Change>('native-composer-change', ({ payload }) => { if (editor) change(editor, payload); }));
    unlisten.push(await ipc.listen<Action>('native-composer-action', ({ payload }) => {
      const entry = editor;
      const { action, text, key } = payload;
      if (!entry && tabHandoff && action === 'key' && (key === 'Tab' || key === 'ShiftTab')) {
        tabHandoff.pending.push(key === 'ShiftTab' ? 'backward' : 'forward');
        if (!hiding) finishHide();
        return;
      }
      if (!entry || webComposition === entry.prompt
        || (host.prompt() !== entry.prompt && !entry.newTask)
        || !activationMatches(entry) || !remember(payload.rev)) return;
      if (action === 'submit' && lastSubmission?.prompt === entry.prompt && payload.rev <= lastSubmission.rev) {
        const session = entry.prompt.dataset.sessionId;
        if (lastSubmission.session === session || bindsPendingDraft(lastSubmission.session, session)) return;
      }
      if (entry.newTask) {
        if (action === 'submit' && text !== undefined) entry.newTask.submit = { text, rev: payload.rev, steer: payload.steer === true };
        if (action === 'escape') entry.newTask.submit = undefined;
        return;
      }
      const sent = entry.activation?.sent;
      if (action === 'submit' && text !== undefined) {
        const data = submittedDraft(entry, text, payload);
        entry.webSelection = undefined;
        pendingWebInput = undefined;
        entry.activation = undefined;
        value.set!.call(entry.prompt, data.text);
        entry.mirror = entry.prompt.value;
      }
      if (action === 'submit' && !popupOpen(entry.prompt)) {
        const pending = sent?.baseRev === payload.rev && sent.id !== payload.mergeId ? sent : undefined;
        submit(entry, { text: text ?? entry.mirror, rev: payload.rev }, payload.steer === true, pending);
      }
      else if (action === 'new-task') {
        entry.activation = undefined;
        entry.submission = undefined;
        undoDraft = undefined;
        const task: NonNullable<Editor['newTask']> = { session: entry.prompt.dataset.sessionId, rev: payload.rev };
        entry.newTask = task;
        const finish = (created?: unknown) => {
          if (!editor || editor.newTask !== task) return;
          task.finished = true;
          if (created === false) {
            task.submit = undefined;
            task.change = undefined;
          }
          if (host.prompt() === editor.prompt && !task.submit) finishNewTask(editor);
          else schedule();
        };
        void Promise.resolve(host.newTask()).then(finish, () => finish(false));
      }
      else if (action === 'paste') { if (payload.paths?.length && host.pastePaths) host.pastePaths(payload.paths); else host.paste(entry.prompt); }
      else if (key === 'ShiftTab' || (key === 'Tab' && !popupOpen(entry.prompt))) {
        // AppKit returns first responder to WebKit before the next DOM control takes focus.
        hide({ forwardTab: key === 'ShiftTab' ? 'backward' : 'forward' });
      }
      else if (key === 'CtrlTab' || key === 'CtrlShiftTab') entry.prompt.dispatchEvent(new KeyboardEvent('keydown', {
        key: 'Tab', code: 'Tab', ctrlKey: true, shiftKey: key === 'CtrlShiftTab', bubbles: true, cancelable: true,
      }));
      else if (action === 'escape' || action === 'submit' || key) {
        const handled = !entry.prompt.dispatchEvent(new KeyboardEvent('keydown', {
          key: action === 'escape' ? 'Escape' : action === 'submit' ? 'Enter' : key, ctrlKey: payload.steer, bubbles: true, cancelable: true,
        }));
        if (key === 'Tab' && !handled) hide({ forwardTab: 'forward' });
      }
      schedule(); resetIdle();
    }));
    unlisten.push(await ipc.listen<Blur>('native-composer-blur', ({ payload }) => {
      const entry = editor;
      if (payload.activationId !== undefined && payload.activationId !== (entry?.activationId ?? resignedActivationId)) return;
      if (!entry) {
        if (resignedActivationId === undefined || !paused) return;
        resignedActivationId = undefined;
        // The reply already handed the text back. A late window blur still determines when to refocus.
        if (payload.reason === 'window') {
          if (document.hasFocus()) { paused = null; schedule(); }
          else restoreOnWindowFocus = true;
        }
        return;
      }
      if (!remember(payload.rev)) return;
      detach(entry);
      if (entry.newTask) finishNewTaskDetach(entry.newTask, payload);
      else finishDetach(entry, payload, entry.activation ? entry.activation.session : entry.prompt.dataset.sessionId);
      restoreOnWindowFocus = payload.reason === 'window';
    }));
  } catch {
    stop();
    return;
  }
  // WK sends a blur on first-responder handoff but retains its focused textarea. Keep its pickers open.
  document.addEventListener('blur', event => {
    if (editor && event.target === editor.prompt && document.activeElement === editor.prompt) event.stopPropagation();
    if (popupHandoff && event.target === popupHandoff && !(event as FocusEvent).relatedTarget
      && (document.activeElement === popupHandoff || document.activeElement === document.body)) event.stopPropagation();
  }, { capture: true, signal });
  document.addEventListener('focusout', event => {
    if (postPaintTimer && event.target === host.prompt()) cancelPostPaint();
    if (editor?.activation && event.target === editor.prompt && !editor.prompt.dataset.nativeInput
      && document.activeElement !== editor.prompt) hide();
  }, { signal });
  document.addEventListener('focusin', event => {
    const prompt = host.prompt();
    clearStalePause(prompt);
    if (event.target !== prompt) { popupHandoff = undefined; paused = null; hide(); return; }
    if ((event as FocusEvent).relatedTarget || (!hiding && event.target !== paused)) paused = null;
    schedule(); resetIdle();
  }, { signal });
  function trackComposition(event: Event): void {
    if (mirroring) return;
    const composing = event.type === 'compositionstart' || (event as InputEvent | KeyboardEvent).isComposing;
    if (!composing && event.type !== 'compositionend') return;
    const prompt = host.prompt();
    if (!prompt || event.target !== prompt || prompt.dataset.nativeInput) return;
    if (composing) {
      webComposition = prompt;
    } else {
      webComposition = undefined;
      compositionEnded++;
      if (paused === prompt) paused = null;
      schedule();
    }
  }
  for (const name of ['compositionstart', 'compositionend', 'beforeinput', 'input', 'keydown', 'keyup']) {
    document.addEventListener(name, trackComposition, { capture: true, signal });
  }
  // WebKit drains the keys it accepted before AppKit took over one event at a time, so some arrive after native
  // edits were mirrored. They were typed first: put them at WebKit's caret, not at the mirrored AppKit caret.
  function relocateLateKey(event: Event): void {
    const entry = editor, input = event as InputEvent;
    if (!entry || entry.late === null || mirroring || !input.isTrusted || input.isComposing || event.target !== entry.prompt) return;
    const { prompt } = entry, late = entry.late;
    if (!late && /^(insert|delete)/.test(input.inputType) && prompt.selectionStart < prompt.selectionEnd && prompt.value === entry.mirror) {
      entry.webSelection = { start: prompt.selectionStart, end: prompt.selectionEnd };
      pendingWebInput = input;
    }
    // AppKit already removed the selection this queued delete targeted. Only a
    // subsequent delete should reach the neighboring text on either side.
    if (late?.selectionReplaced && /^delete(Content|Word)(Backward|Forward)$/.test(input.inputType)) {
      holdLateWindow(entry);
      late.selectionReplaced = false;
      event.preventDefault();
      return;
    }
    entry.pageFirst = true;
    if (!prompt.dataset.nativeInput) return;
    holdLateWindow(entry);
    if (!late) return; // Nothing was mirrored yet, so WebKit's caret is still its own.
    const placed = placeLateKey(prompt.value, late, input.inputType, input.data ?? input.dataTransfer?.getData('text/plain') ?? null);
    if (placed === undefined) return; // Not a key edit: it lands at WebKit's caret and is rebased like any page edit.
    event.preventDefault();
    if (!placed) return;
    const { edit } = placed, edited = spliceSnapshot(webSnapshot(prompt, lastRev), edit.start, edit.end, edit.text);
    value.set!.call(prompt, edited.text);
    prompt.setSelectionRange(edited.selectionStart, edited.selectionEnd);
    entry.late = placed.late;
    mirroring = true;
    try { host.onInput(prompt, false, true); } finally { mirroring = false; }
    schedule();
  }
  document.addEventListener('beforeinput', relocateLateKey, { capture: true, signal });
  document.addEventListener('input', event => {
    const entry = editor, pending = pendingWebInput;
    pendingWebInput = undefined;
    if (mirroring || !entry?.webSelection || event.target !== entry.prompt) return;
    if (pending) {
      if (pending.defaultPrevented) { entry.webSelection = undefined; return; }
      entry.webSelection.edited = true;
    }
  }, { capture: true, signal });
  document.addEventListener('keydown', event => {
    const prompt = host.prompt();
    if (event.defaultPrevented || !event.metaKey || event.ctrlKey || event.altKey || event.key?.toLowerCase() !== 'z'
      || !prompt || document.activeElement !== prompt || prompt.dataset.nativeInput || prompt.value
      || webComposition === prompt || !hasDraftUndo(prompt) || !canActivate(prompt, host, forcedColors)) return;
    // After the web caret park restores DOM focus, the first Undo still belongs to AppKit.
    event.preventDefault();
    event.stopPropagation();
    paused = null;
    undoRequest = { prompt, session: prompt.dataset.sessionId, direction: event.shiftKey ? 'redo' : 'undo' };
    schedule();
  }, { capture: true, signal });
  for (const name of ['pointerdown', 'keydown', 'input']) document.addEventListener(name, event => {
    if (name === 'input' && mirroring) return;
    if (event.target === paused && !hiding) paused = null;
    if (event.target === host.prompt()) { schedule(); resetIdle(); }
  }, { signal });
  document.addEventListener('visibilitychange', gate, { signal });
  forcedColors.addEventListener('change', () => { invalidateStyle(); gate(); }, { signal });
  window.addEventListener('focus', () => {
    if (restoreOnWindowFocus) { restoreOnWindowFocus = false; paused = null; schedule(); }
  }, { signal });
  for (const name of ['resize', 'pandacode-theme-change', 'pandacode-palette-change', 'pandacode-ui-scale-change']) {
    window.addEventListener(name, invalidateStyle, { signal });
  }
  window.addEventListener('scroll', () => { if (editor) schedule(); }, { capture: true, passive: true, signal });
  const root = document.documentElement;
  mutations.observe(root, { attributes: true, attributeFilter: SURFACE_ATTRIBUTES });
  mutations.observe(document.body, { childList: true });
  for (const selector of GATE_CONTAINERS) {
    const node = document.querySelector(selector), composer = selector === '#composer-area';
    if (node) mutations.observe(node, { attributes: true, childList: composer, subtree: composer, attributeFilter: GATE_ATTRIBUTES });
  }
  schedule();
  return { active: () => Boolean(editor) };
}

/** Keep the post-paint caller small and reuse the existing workspace input and attachment paths. */
export default function startNativeComposer(...args: Parameters<typeof pageHost>): Promise<void> {
  return installNativeComposer(pageHost(...args), false).then(() => undefined);
}
