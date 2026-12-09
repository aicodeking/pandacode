import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { FLAT_FADE_MS } from './flat-look-fade.ts';

type Rgba = [number, number, number, number];
type Rect = { x: number; y: number; width: number; height: number };
type Style = {
  bg: Rgba; fg: Rgba; muted: Rgba; caret: Rgba;
  fontSize: number; lineHeight: number;
  padTop: number; padRight: number; padBottom: number; padLeft: number;
  light: boolean;
};
export interface NativeComposerSync {
  active: boolean;
  rect?: Rect;
  zoom?: number;
  text?: string | null;
  selectionStart?: number | null;
  selectionEnd?: number | null;
  baseRev?: number;
  activationId?: string;
  forceText?: boolean;
  expectedRev?: number;
  submittedText?: string;
  resetUndo?: boolean;
  undo?: Undo;
  placeholder?: string;
  accessibilityHelp?: string;
  editable?: boolean;
  popupOpen?: boolean;
  style?: Style;
}
type Snapshot = { text: string; selectionStart: number; selectionEnd: number; rev: number };
type Change = Snapshot & { composing: boolean };
type Action = { action: 'submit' | 'new-task' | 'escape' | 'paste' | 'key'; text?: string; key?: string; steer?: boolean; paths?: string[]; rev: number };
type Submission = { text: string; rev: number };
type Undo = 'undo' | 'redo';
type TabDirection = 'forward' | 'backward';
type Hidden = Snapshot & { tabForwarded?: boolean };
type Blur = Snapshot & { reason: 'resign' | 'window' };
type SyncResult = { rev: number; active: boolean; composing?: boolean; conflict?: Change; snapshot?: Change };
type Ipc = { invoke: typeof invoke; listen: typeof listen };
type Host = {
  prompt(): HTMLTextAreaElement | null;
  ownedElsewhere(): boolean;
  dictating(): boolean;
  onInput(prompt: HTMLTextAreaElement, composing: boolean, textChanged: boolean): void;
  submit(steer: boolean): void;
  newTask(): unknown;
  paste(prompt: HTMLTextAreaElement): void;
  pastePaths?: (paths: string[]) => void;
  park(): void;
};

const IDLE_PARK_MS = 2_000;
/** A rebase base whose AppKit revision is unknown: the sync omits baseRev, so AppKit replies with its text. */
const UNKNOWN_REV = -1;
const PENDING_DRAFT_PREFIX = 'pending-draft:'; // Matches the workspace's temporary session IDs.
const clamp = (value: number): number => Math.max(0, Math.min(1, value));

/** WebKit serializes colors from color-mix() as color(srgb …). AppKit expects normalized channels. */
export function parseCssColor(color: string): Rgba | undefined {
  color = color.trim().toLowerCase();
  if (color === 'transparent') return [0, 0, 0, 0];
  const hex = /^#([\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/.exec(color)?.[1];
  if (hex) {
    const pairs = hex.length < 5 ? Array.from(hex, char => char + char) : hex.match(/../g)!;
    const [r, g, b, a = 1] = pairs.map(pair => parseInt(pair, 16) / 255);
    return [r, g, b, a];
  }
  const match = /^(rgba?\(|color\(srgb\s+)([^)]+)\)$/.exec(color);
  if (!match) return;
  const parts = match[2].split(/[\s,/]+/).filter(Boolean);
  if (parts.length < 3 || parts.length > 4) return;
  const divisor = match[1].startsWith('rgb') ? 255 : 1;
  const [r, g, b, a = 1] = parts.map((part, index) => clamp(parseFloat(part) / (part.endsWith('%') ? 100 : index === 3 ? 1 : divisor)));
  if ([r, g, b, a].every(Number.isFinite)) return [r, g, b, a];
}

/** The first layer is nearest the editor. Stop at an opaque surface before visiting farther ancestors. */
export function opaqueBackground(layers: Iterable<Rgba>, fallback: Rgba): Rgba {
  let red = 0, green = 0, blue = 0, remaining = 1;
  for (const [r, g, b, alpha] of layers) {
    const coverage = remaining * alpha;
    red += r * coverage; green += g * coverage; blue += b * coverage;
    remaining *= 1 - alpha;
    if (!remaining) break;
  }
  return [red + fallback[0] * remaining, green + fallback[1] * remaining, blue + fallback[2] * remaining, 1];
}

export function canActivate(prompt: HTMLTextAreaElement, host: Pick<Host, 'ownedElsewhere' | 'dictating'>, forcedColors: MediaQueryList): boolean {
  return !popupOpen(prompt) && activationRect(prompt, host, forcedColors) !== undefined;
}

function activationRect(prompt: HTMLTextAreaElement, host: Pick<Host, 'ownedElsewhere' | 'dictating'>, forcedColors: MediaQueryList): DOMRect | undefined {
  if (!prompt.isConnected || prompt.disabled || prompt.readOnly || document.hidden || prompt.dataset.caretPark
    || forcedColors.matches || host.dictating() || host.ownedElsewhere() || prompt.closest('[hidden], [inert]')) return;
  const rect = prompt.getBoundingClientRect();
  if (!(rect.width >= 20 && rect.height >= 16)) return;
  const css = getComputedStyle(prompt);
  if (css.visibility === 'visible' && css.opacity !== '0') return rect;
}

function* backgroundLayers(element: Element): Generator<Rgba> {
  for (let ancestor: Element | null = element; ancestor; ancestor = ancestor.parentElement) {
    const color = parseCssColor(getComputedStyle(ancestor).backgroundColor);
    if (color) yield color;
  }
}

/** IPC uses byte-valued RGB channels and normalized alpha. Keep blending in normalized sRGB. */
const nativeColor = ([r, g, b, a]: Rgba): Rgba => [r * 255, g * 255, b * 255, a];

function sampleStyle(prompt: HTMLTextAreaElement): Style {
  // CSS masks the live WebKit text while AppKit owns it. Read the original inks in the same task.
  const masked = prompt.dataset.nativeInput;
  if (masked) delete prompt.dataset.nativeInput;
  try {
    const css = getComputedStyle(prompt), light = document.documentElement.dataset.theme !== 'dark';
    const fg = parseCssColor(css.color) ?? (light ? [0, 0, 0, 1] : [1, 1, 1, 1]);
    const muted = parseCssColor(getComputedStyle(prompt, '::placeholder').color) ?? parseCssColor(css.getPropertyValue('--muted')) ?? fg;
    const surface = prompt.closest('.composer-input, .composer-box, .composer') ?? prompt;
    const fallback = parseCssColor(css.getPropertyValue('--bg')) ?? (light ? [1, 1, 1, 1] : [0, 0, 0, 1]);
    const bg = opaqueBackground(backgroundLayers(surface), fallback);
    const fontSize = parseFloat(css.fontSize);
    return { bg: nativeColor(bg), fg: nativeColor(fg), muted: nativeColor(muted), caret: nativeColor(parseCssColor(css.caretColor) ?? fg),
      fontSize, lineHeight: parseFloat(css.lineHeight) || fontSize,
      padTop: parseFloat(css.paddingTop), padRight: parseFloat(css.paddingRight), padBottom: parseFloat(css.paddingBottom), padLeft: parseFloat(css.paddingLeft), light };
  } finally {
    if (masked) prompt.dataset.nativeInput = masked;
  }
}

type Editor = {
  prompt: HTMLTextAreaElement; box: Element; mirror: string; composing: boolean;
  appearance?: Style; geometry?: string; pendingChange?: Change; forcing: boolean; descriptionNodes?: Element[];
  deferredWrite?: boolean;
  /** Where WebKit's caret was when AppKit took over, in textarea offsets (see `relocateLateKey`). */
  late?: { start: number; end: number };
  /** The newest text AppKit reported, with its revision. A stale one is still a safe rebase base: AppKit refuses it. */
  native?: Change;
  submission?: Submission & { session: string | undefined; cleared?: boolean };
  /** `rebase`: a page edit merged onto AppKit's text after takeover (see `sync`), not a takeover itself. */
  activation?: { session: string | undefined; id?: string; native?: Change; flushed?: boolean; keepDraftSelection?: boolean; rebase?: boolean };
  newTask?: { session: string | undefined; rev: number; change?: Change; submit?: Submission & { steer: boolean }; finished?: boolean };
};
const popupOpen = (prompt: HTMLTextAreaElement): boolean => prompt.getAttribute('aria-expanded') === 'true';

function bindsPendingDraft(previous: string | undefined, current: string | undefined): boolean {
  return Boolean(previous?.startsWith(PENDING_DRAFT_PREFIX) && current && !current.startsWith(PENDING_DRAFT_PREFIX));
}

function submittedClear(entry: Editor) {
  const submission = entry.submission;
  const session = entry.prompt.dataset.sessionId;
  if (submission?.cleared && (submission.session === session || bindsPendingDraft(submission.session, session))) return submission;
}

function removeSubmittedText(submitted: Submission, native: Snapshot): Snapshot {
  if (native.rev <= submitted.rev) return { text: '', selectionStart: 0, selectionEnd: 0, rev: native.rev };
  return native.text.startsWith(submitted.text) ? spliceSnapshot(native, 0, submitted.text.length, '') : native;
}

function webSnapshot(prompt: HTMLTextAreaElement, rev: number): Snapshot {
  return { text: prompt.value, selectionStart: prompt.selectionStart, selectionEnd: prompt.selectionEnd, rev };
}

function textEdit(base: string, { text, selectionStart }: Snapshot) {
  // Walk whole code points but keep offsets in UTF-16, like both editors.
  let start = 0, end = base.length, textEnd = text.length;
  while (start < end && start < textEnd && base.codePointAt(start) === text.codePointAt(start)) {
    start += base.codePointAt(start)! > 0xffff ? 2 : 1;
  }
  function sharedTailWidth(floor: number): number {
    if (end <= floor || textEnd <= floor || base[end - 1] !== text[textEnd - 1]) return 0;
    const unit = base.charCodeAt(end - 1);
    const size = unit >= 0xdc00 && unit <= 0xdfff ? 2 : 1;
    if (size === 2 && (end - 2 < floor || textEnd - 2 < floor || base[end - 2] !== text[textEnd - 2])) return 0;
    return size;
  }
  for (let size = sharedTailWidth(start); size; size = sharedTailWidth(start)) {
    end -= size;
    textEnd -= size;
  }
  // A repeated run can have several equivalent edit locations. Prefer the one ending at the caret.
  for (let size = sharedTailWidth(0); size && size <= start && textEnd - size >= selectionStart; size = sharedTailWidth(0)) {
    start -= size;
    end -= size;
    textEnd -= size;
  }
  return { start, end, text: text.slice(start, textEnd) };
}

/** Moves an offset through an edit. An insertion at the offset stays after it. */
function shiftOffset(offset: number, edit: { start: number; end: number; text: string }): number {
  if (offset <= edit.start) return offset;
  return offset >= edit.end ? offset + edit.text.length - (edit.end - edit.start) : edit.start;
}

function spliceSnapshot(snapshot: Snapshot, start: number, end: number, text: string): Snapshot {
  const shift = (offset: number) => offset < start ? offset : Math.max(start, offset - (end - start)) + text.length;
  return { ...snapshot, text: snapshot.text.slice(0, start) + text + snapshot.text.slice(end),
    selectionStart: shift(snapshot.selectionStart), selectionEnd: shift(snapshot.selectionEnd) };
}

/** Rebase the earlier editor's change onto the later draft, keeping the later selection. */
function mergeHandoff(base: string, earlier: Snapshot, later: Snapshot): Snapshot {
  if (base === earlier.text) return later;
  const first = textEdit(base, earlier), second = textEdit(base, later);
  if (first.end <= second.start) return spliceSnapshot(later, first.start, first.end, first.text);
  const offset = second.text.length - (second.end - second.start);
  if (second.end <= first.start && second.start < first.start) {
    return spliceSnapshot(later, first.start + offset, first.end + offset, first.text);
  }
  // Overlapping replacements keep both insertions in typing order and remove the union of the old ranges.
  const end = second.start + second.text.length;
  const tail = spliceSnapshot(later, end, Math.max(end, first.end + offset), '');
  return spliceSnapshot(tail, Math.min(first.start, second.start), second.start, first.text);
}

function moveFocus(prompt: HTMLTextAreaElement, backwards: boolean): void {
  const from = document.activeElement;
  const stops = [...document.querySelectorAll<HTMLElement>(
    'a[href], area[href], button, input, select, textarea, iframe, summary, [contenteditable], [tabindex]',
  )].filter(element => element === prompt || (
    element.tabIndex >= 0 && !element.matches(':disabled, [disabled]') && !element.closest('[hidden], [inert]')
    && element.getClientRects().length > 0 && getComputedStyle(element).visibility === 'visible'
  ));
  const index = stops.findIndex(element => element === from);
  if (index < 0) return;
  const next = stops[(index + (backwards ? -1 : 1) + stops.length) % stops.length];
  if (next !== from) next.focus({ focusVisible: true } as FocusOptions);
}

export async function installNativeComposer(host: Host, preview: boolean, ipc: Ipc = { invoke, listen }) {
  if (preview || !/Mac/i.test(navigator.platform)) return;
  const tauri = (window as Window & { __TAURI_INTERNALS__?: Partial<{ invoke: typeof invoke; transformCallback: unknown }> }).__TAURI_INTERNALS__;
  if (typeof tauri?.invoke !== 'function' || typeof tauri.transformCallback !== 'function'
    || typeof window.__TAURI_EVENT_PLUGIN_INTERNALS__?.unregisterListener !== 'function') return;
  const forcedColors = matchMedia('(forced-colors: active)');
  if (forcedColors.matches) return;

  let editor: Editor | undefined, paused: HTMLTextAreaElement | null = null;
  let pausedSession: string | undefined, deferredSession: string | undefined;
  let webComposition: HTMLTextAreaElement | undefined, compositionEnded = 0;
  let cachedAppearance: Style | undefined, mirroring = false;
  let nativeDraft: { prompt: HTMLTextAreaElement; session: string | undefined } | undefined;
  let undoDraft: { prompt: HTMLTextAreaElement; session: string | undefined } | undefined;
  let undoRequest: { prompt: HTMLTextAreaElement; session: string | undefined; direction: Undo } | undefined;
  let pendingDetach: { entry: Editor; native: Snapshot; session: string | undefined; atHide?: Snapshot } | undefined;
  let lastSubmission: { prompt: HTMLTextAreaElement; session: string | undefined; rev: number } | undefined;
  let popupHandoff: HTMLTextAreaElement | undefined;
  let tabHandoff: { prompt: HTMLTextAreaElement; session: string | undefined; pending: TabDirection[] } | undefined;
  let frame = 0, postPaintTimer = 0, idleTimer = 0, lastRev = 0, activationSequence = 0, fadeTimer = 0;
  let stopped = false, restoreOnWindowFocus = false;
  let syncing: Promise<void> | undefined, hiding: Promise<void> | undefined;
  const listeners = new AbortController(), signal = listeners.signal;
  const unlisten: Array<() => void> = [];
  const value = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!;
  const resize = new ResizeObserver(() => schedule());
  const descriptionChanges = new MutationObserver(() => schedule());

  function describePrompt(entry: Editor): string {
    const { prompt } = entry;
    const ids = prompt.getAttribute('aria-describedby')?.match(/\S+/g) ?? [];
    const nodes = ids.map(id => document.getElementById(id)).filter(node => node !== null);
    if (nodes.length !== entry.descriptionNodes?.length || nodes.some((node, i) => node !== entry.descriptionNodes?.[i])) {
      descriptionChanges.disconnect();
      for (const node of nodes) {
        descriptionChanges.observe(node, { subtree: true, childList: true, characterData: true });
        if (node.parentElement) descriptionChanges.observe(node.parentElement, { childList: true });
      }
      entry.descriptionNodes = nodes;
    }
    return nodes.map(node => node.textContent?.trim()).filter(Boolean).join(' ') || prompt.getAttribute('aria-description')?.trim() || '';
  }

  function remember(rev: number): boolean {
    if (rev < lastRev) return false;
    lastRev = rev;
    return true;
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
  function mirror(entry: Editor, data: Snapshot, notifySelection = false): void {
    const { prompt } = entry;
    const changed = prompt.value !== data.text;
    // The first mirror moves the textarea caret off WebKit's own: remember it for keys WebKit still delivers.
    const late = entry.late ?? { start: prompt.selectionStart, end: prompt.selectionEnd };
    if (changed) {
      const edit = textEdit(prompt.value, data);
      entry.late = { start: shiftOffset(late.start, edit), end: shiftOffset(late.end, edit) };
      value.set!.call(prompt, data.text);
    } else entry.late = late;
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
  function change(entry: Editor, data: Change): void {
    if (!remember(data.rev)) return;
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
    const written = entry.prompt.value !== entry.mirror;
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
    else if (!written) mirror(entry, data, true);
    else if (!data.composing) {
      const restored = mergeHandoff(entry.mirror, webSnapshot(entry.prompt, data.rev), data);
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
  function detach(entry: Editor, yieldPopup = false): void {
    editor = undefined;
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
  function finishDetach(entry: Editor, native: Snapshot, session: string | undefined, atHide?: Snapshot): void {
    const { prompt, mirror: base, activation } = entry;
    if (prompt.dataset.sessionId !== session) return;
    if (webComposition === prompt) { pendingDetach = { entry, native, session, atHide }; return; }
    if (activation?.keepDraftSelection && !native.text) return;
    const web = webSnapshot(prompt, native.rev);
    const cleared = submittedClear(entry);
    if (cleared) {
      mirror(entry, mergeHandoff('', removeSubmittedText(cleared, native), web));
      return;
    }
    noteNativeEdit(entry, native);
    if (atHide) {
      // Page edits from before the hide (keys WebKit accepted before AppKit took over) precede AppKit's last keys.
      // Edits WebKit made since the hide follow them, and its caret stays where the user is now typing.
      const older = atHide.text === base ? native : mergeHandoff(base, atHide, native);
      const edited = web.text !== atHide.text || web.selectionStart !== atHide.selectionStart || web.selectionEnd !== atHide.selectionEnd;
      mirror(entry, edited ? mergeHandoff(atHide.text, older, web) : older);
      return;
    }
    const data = web.text !== base && !activation && !entry.deferredWrite
      ? mergeHandoff(base, native, web)
      : web.text === base ? native : mergeHandoff(base, web, native);
    mirror(entry, data);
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
    window.clearTimeout(fadeTimer);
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
  function submit(entry: Editor, submitted: Submission, steer: boolean): void {
    const session = entry.prompt.dataset.sessionId;
    lastSubmission = { prompt: entry.prompt, session, rev: submitted.rev };
    entry.submission = { ...submitted, session };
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
  function attach(prompt: HTMLTextAreaElement, nativeFocused = false): Editor {
    tabHandoff = undefined;
    const box = prompt.closest('.composer-box, .composer') ?? prompt;
    // Programmatic replacements do not emit input. Watch this prompt only while it is bridged.
    Object.defineProperty(prompt, 'value', { configurable: true, get: value.get, set(text: string) {
      const entry = editor;
      const submission = entry?.submission;
      const session = prompt.dataset.sessionId;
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
    if (nativeFocused) prompt.dataset.nativeInput = '1';
    const activation = nativeFocused ? undefined : {
      session: prompt.dataset.sessionId, id: `${performance.timeOrigin}:${++activationSequence}`,
    };
    return { prompt, box, mirror: prompt.value, composing: false, forcing: false, activation };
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
      const { newTask } = editor;
      detach(editor);
      editor = attach(prompt, true);
      editor.newTask = newTask;
    }
    const entry = editor ??= attach(prompt);
    if (entry.newTask) {
      const task = entry.newTask;
      if (task.session === session || (task.submit && !task.finished && !session?.startsWith(PENDING_DRAFT_PREFIX))) return;
      finishNewTask(entry);
      if (editor !== entry || host.prompt() !== prompt || prompt.dataset.sessionId !== session) { schedule(); return; }
    }
    const { x, y, width, height } = bounds;
    const root = getComputedStyle(document.documentElement);
    const layout: Partial<NativeComposerSync> = { rect: { x, y, width, height }, zoom: parseFloat(root.getPropertyValue('--page-zoom')) || 1,
      placeholder: prompt.placeholder, accessibilityHelp: describePrompt(entry), editable: true, popupOpen: false };
    const appearance = entry.appearance ??= (cachedAppearance ??= sampleStyle(prompt));
    const geometry = JSON.stringify({ ...layout, appearance }), initial = entry.geometry === undefined;
    if (!entry.activation && !initial && !entry.composing && prompt.value !== entry.mirror && !submittedClear(entry)) {
      // A page edit (a key WebKit accepted before the takeover, an inserted name, a programmatic write) is based on
      // the mirror. Forcing it would erase AppKit keys typed since, so rebase it onto AppKit's text like a takeover.
      const end = entry.mirror.length;
      const native = entry.native?.text === entry.mirror ? entry.native
        : { text: entry.mirror, selectionStart: end, selectionEnd: end, rev: UNKNOWN_REV, composing: false };
      entry.activation = { session, native, rebase: true };
    }
    const activation = entry.activation, native = activation?.native;
    if (native?.composing) return;
    const web = webSnapshot(prompt, lastRev);
    const merged = native && (activation?.keepDraftSelection && !native.text ? web : mergeHandoff(entry.mirror, web, native));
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
    const baseRev = native ? native.rev : lastRev;
    const state: NativeComposerSync = { active: true, ...layout, ...(baseRev === UNKNOWN_REV ? {} : { baseRev }) };
    if (activation?.id && !prompt.dataset.nativeInput) state.activationId = activation.id;
    state.style = appearance; // IPC field name for AppKit appearance.
    if (sendWebText || merged) {
      const { text, selectionStart, selectionEnd } = requested;
      Object.assign(state, { text, selectionStart, selectionEnd });
    }
    if (forceText) state.forceText = true;
    if (submitted) Object.assign(state, { expectedRev: submitted.rev, submittedText: submitted.text });
    if (resetUndo || submitted) state.resetUndo = true;
    if (undo) state.undo = undo;
    undoRequest = undefined;
    const endedAtRequest = compositionEnded;
    let retryActivation = false;
    let reconcileActivation = false;
    syncing = ipc.invoke<SyncResult>('native_composer_sync', { state }).then(result => {
      remember(result.rev);
      entry.forcing = false;
      const sentText = result.active && (sendWebText || merged) ? { ...requested, rev: result.rev, composing: false } : undefined;
      const known = result.conflict ?? result.snapshot ?? sentText;
      if (known && known.rev >= (entry.native?.rev ?? UNKNOWN_REV)) entry.native = known;
      const conflict = sendWebText && !activation ? result.conflict : undefined;
      if (result.active && !result.conflict) {
        nativeDraft = { prompt, session };
        if (resetUndo && undoDraft?.session !== session) undoDraft = undefined;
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
          detach(entry);
          retryActivation = Boolean(result.composing && compositionEnded !== endedAtRequest);
          if (retryActivation) paused = null;
        }
        return;
      }
      if (attached && activation && activation.session !== prompt.dataset.sessionId) { hide(); return; }
      const relinquish = attached && activation && webComposition === prompt;
      const canMirror = attached && !relinquish;
      if (canMirror && !prompt.dataset.nativeInput) { prompt.dataset.nativeInput = '1'; resetIdle(); }
      // Retain the common base until AppKit accepts the reconciliation at the expected revision.
      if (activation && entry.activation === activation) {
        const inFlight = activation.native;
        if (merged && !result.conflict) {
          const committed = { ...merged, rev: result.rev, composing: false };
          const latest = inFlight && inFlight.rev > result.rev ? inFlight : committed;
          if (canMirror && prompt.value !== web.text) {
            // Page edits made during the flight were typed before the AppKit keys in `committed`: they go first.
            mirror(entry, mergeHandoff(web.text, webSnapshot(prompt, latest.rev), committed));
            entry.mirror = committed.text;
            activation.native = latest;
          } else {
            entry.activation = undefined;
            entry.mirror = web.text;
            if (canMirror) change(entry, latest);
          }
        } else {
          const latest = inFlight && inFlight.rev >= result.rev ? inFlight : result.conflict ?? result.snapshot;
          activation.native = latest ?? { ...web, rev: result.rev, composing: false };
          if (canMirror && prompt.value === entry.mirror) {
            entry.activation = undefined;
            if (latest) change(entry, latest);
          } else if (canMirror && activation.rebase && latest?.composing) change(entry, latest);
        }
        reconcileActivation = canMirror && (prompt.value !== entry.mirror || Boolean(merged && result.conflict));
      }
      if (!attached) return;
      if (relinquish) { hide(); return; }
      const pending = entry.pendingChange;
      entry.pendingChange = undefined;
      const response = conflict ?? result.snapshot;
      const latest = pending && (!response || pending.rev > response.rev || pending.rev === conflict?.rev) ? pending : response;
      if (latest) {
        if (submitted && !conflict && prompt.value !== requested.text && !latest.composing && latest.rev >= result.rev) {
          entry.activation = { session, native: latest };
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
        || (editor.activation && editor.activation.session !== prompt.dataset.sessionId)
        : !editor.newTask || !prompt || popupOpen(prompt)))) hide();
    else if (editor && prompt === editor.prompt && popupOpen(prompt)) hide({ yieldPopup: document.activeElement === prompt });
    if (editor || (!hiding && prompt && prompt !== paused && document.activeElement === prompt && !popupOpen(prompt))) schedule();
  }
  const mutations = new MutationObserver(records => {
    if (records.some(record => record.target === document.documentElement)) {
      invalidateStyle();
      // A root flip can start the flat-look cross-fade (flat-look-fade.ts), so the sample above may catch the old fill
      // mid-fade: sample again once the fade is over.
      window.clearTimeout(fadeTimer);
      fadeTimer = window.setTimeout(() => { fadeTimer = 0; if (!stopped) invalidateStyle(); }, FLAT_FADE_MS + 50);
    }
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
        || (entry.activation && entry.activation.session !== entry.prompt.dataset.sessionId) || !remember(payload.rev)) return;
      if (action === 'submit' && lastSubmission?.prompt === entry.prompt && payload.rev <= lastSubmission.rev) {
        const session = entry.prompt.dataset.sessionId;
        if (lastSubmission.session === session || bindsPendingDraft(lastSubmission.session, session)) return;
      }
      if (entry.newTask) {
        if (action === 'submit' && text !== undefined) entry.newTask.submit = { text, rev: payload.rev, steer: payload.steer === true };
        if (action === 'escape') entry.newTask.submit = undefined;
        return;
      }
      if (action === 'submit' && text !== undefined) {
        const current = webSnapshot(entry.prompt, payload.rev);
        const data = entry.activation ? mergeHandoff(entry.mirror, current, { ...current, text }) : { ...current, text };
        entry.activation = undefined;
        value.set!.call(entry.prompt, data.text);
        entry.mirror = entry.prompt.value;
      }
      if (action === 'submit' && !popupOpen(entry.prompt)) {
        submit(entry, { text: text ?? entry.mirror, rev: payload.rev }, payload.steer === true);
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
      if (!entry || !remember(payload.rev)) return;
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
    const entry = editor, input = event as InputEvent, late = entry?.late;
    if (!entry || !late || mirroring || !input.isTrusted || input.isComposing || event.target !== entry.prompt
      || !entry.prompt.dataset.nativeInput) return;
    const insert = input.inputType === 'insertText' ? input.data || undefined : input.inputType === 'deleteContentBackward' ? '' : undefined;
    if (insert === undefined) return; // Other edits land at WebKit's caret and are rebased like any page edit.
    const { prompt } = entry;
    let start = late.start;
    if (!insert && start === late.end && start > 0) start -= start > 1 && prompt.value.codePointAt(start - 2)! > 0xffff ? 2 : 1;
    event.preventDefault();
    const edited = spliceSnapshot(webSnapshot(prompt, lastRev), start, late.end, insert);
    value.set!.call(prompt, edited.text);
    prompt.setSelectionRange(edited.selectionStart, edited.selectionEnd);
    entry.late = { start: start + insert.length, end: start + insert.length };
    mirroring = true;
    try { host.onInput(prompt, false, true); } finally { mirroring = false; }
    schedule();
  }
  document.addEventListener('beforeinput', relocateLateKey, { capture: true, signal });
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
  mutations.observe(root, {
    attributes: true,
    attributeFilter: ['data-streaming', 'data-theme', 'data-solid-surfaces', 'data-idle-shed', 'data-costly-paint', 'data-vsix', 'data-native-material'],
  });
  mutations.observe(document.body, { childList: true });
  for (const selector of ['.workspace', '.main-pane', '.conversation-pane', '#dialog', '#composer-area']) {
    const node = document.querySelector(selector);
    if (node) mutations.observe(node, { attributes: true, childList: selector === '#composer-area', subtree: selector === '#composer-area',
      attributeFilter: ['open', 'hidden', 'class', 'aria-expanded', 'aria-description', 'aria-describedby', 'disabled', 'readonly', 'data-voice-active', 'data-voice-compact', 'data-caret-park', 'data-session-id', 'placeholder'] });
  }
  schedule();
  return { active: () => Boolean(editor) };
}

/** Keep the post-paint caller small and reuse the existing workspace input and attachment paths. */
export default function startNativeComposer(submit: Host['submit'], newTask: () => Promise<boolean>, park: Host['park'],
  state: { sessionId: string; drafts: Map<string, string> }, voice: { ownsThread(id: string): boolean }, deleted: ReadonlySet<string>,
  report: (error: unknown) => void, pastePaths?: Host['pastePaths']): Promise<void> {
  return installNativeComposer({
    prompt: () => document.querySelector<HTMLTextAreaElement>('#prompt'),
    ownedElsewhere: () => Boolean(document.querySelector('dialog[open], .settings-open, .terminal-maximized, .design-studio-full, .thread-closed, .design-studio-entering, .floating-menu:not(.slash-menu,.file-mention-menu,.agent-updates-popup)')),
    dictating: () => voice.ownsThread(state.sessionId), submit, newTask: () => newTask().catch(report), park,
    onInput: (prompt, isComposing, textChanged) => {
      if (prompt.isConnected) {
        if (textChanged) prompt.dispatchEvent(new InputEvent('input', { bubbles: true, isComposing }));
        else document.dispatchEvent(new Event('selectionchange'));
      } else if (textChanged && prompt.dataset.sessionId && !deleted.has(prompt.dataset.sessionId)) state.drafts.set(prompt.dataset.sessionId, prompt.value);
    },
    paste: prompt => { prompt.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true })); },
    pastePaths,
  }, false).then(() => undefined);
}
