/* What the AppKit composer (native-composer.ts) reads from the page and trades with AppKit: the prompt's look (colours
 * resolved to opaque sRGB, type metrics, padding), whether it can be drawn over, its text and accessibility help, the
 * next focus stop for a Tab handed back, the workspace host, and the IPC and editor shapes. */
import { FLAT_FADE_MS } from './flat-look-fade.ts';
import type { Late, SelectedRange, Snapshot } from './native-composer-merge.ts';

export type Rgba = [number, number, number, number];
export type Style = {
  bg: Rgba; fg: Rgba; muted: Rgba; caret: Rgba;
  fontSize: number; lineHeight: number;
  padTop: number; padRight: number; padBottom: number; padLeft: number;
  light: boolean;
};
type Rect = { x: number; y: number; width: number; height: number };
export type Undo = 'undo' | 'redo';
/** `native_composer_sync`'s state (native_composer.rs `SyncState`). */
export interface NativeComposerSync {
  active: boolean;
  rect?: Rect;
  zoom?: number;
  text?: string | null;
  selectionStart?: number | null;
  selectionEnd?: number | null;
  baseRev?: number;
  mergeId?: number;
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
  /** How long AppKit fades to a new `style`'s colours, in ms (see `fadeMs`). */
  fadeMs?: number;
}
export type NativeSnapshot = Snapshot & { mergeId?: number; nativeEdit?: boolean };
export type Change = NativeSnapshot & { composing: boolean };
export type Action = { action: 'submit' | 'new-task' | 'escape' | 'paste' | 'key';
  text?: string; key?: string; steer?: boolean; paths?: string[]; rev: number; mergeId?: number };
export type Submission = { text: string; rev: number };
export type TabDirection = 'forward' | 'backward';
export type Hidden = NativeSnapshot & { tabForwarded?: boolean };
export type Blur = NativeSnapshot & { reason: 'resign' | 'window'; activationId?: string };
export type SyncResult = { rev: number; active: boolean; composing?: boolean; conflict?: Change; snapshot?: Change };

/** What else can own the keyboard or hide the prompt. */
export type Gate = { ownedElsewhere(): boolean; dictating(): boolean };
export type Host = Gate & {
  prompt(): HTMLTextAreaElement | null;
  onInput(prompt: HTMLTextAreaElement, composing: boolean, textChanged: boolean): void;
  submit(steer: boolean): void;
  newTask(): unknown;
  paste(prompt: HTMLTextAreaElement): void;
  pastePaths?: (paths: string[]) => void;
  park(): void;
};

/** The page edit in flight, kept until AppKit reports whether it applied the matching merge ID. */
export type SentMerge = { id: number; baseRev: number; web: string; merged: Snapshot; first: boolean };
export type Editor = {
  prompt: HTMLTextAreaElement; box: Element; mirror: string; composing: boolean;
  /** The explicit AppKit takeover that owns this editor, including after the takeover has settled. */
  activationId: string;
  appearance?: Style; geometry?: string; pendingChange?: Change; forcing: boolean; descriptionNodes?: Element[];
  deferredWrite?: boolean;
  /** Where WebKit's caret was when AppKit took over, in textarea offsets (see `relocateLateKey`). `null` once WebKit's
   * queue has drained: no key for `LATE_KEY_MS` since the takeover or the last late key. */
  late?: Late | null;
  /** The selection a trusted WebKit edit replaced before AppKit's first mirror. `edited` is set once WebKit commits
   * the resulting `input` event, distinguishing a same-value replacement from navigation or a cancelled `beforeinput`. */
  webSelection?: SelectedRange & { edited?: boolean };
  /** The page edits AppKit has not accepted yet came before its unmirrored keys (see `editsFirst`). */
  pageFirst?: boolean;
  /** The newest text AppKit reported, with its revision. A stale one is still a safe rebase base: AppKit refuses it. */
  native?: Change;
  submission?: Submission & { session: string | undefined; cleared?: boolean; pendingMerge?: SentMerge };
  /** `rebase`: a page edit merged onto AppKit's text after takeover (see `sync`), not a takeover itself. */
  activation?: { session: string | undefined; id?: string; native?: Change; flushed?: boolean; keepDraftSelection?: boolean; rebase?: boolean;
    sent?: SentMerge };
  newTask?: { session: string | undefined; rev: number; change?: Change; submit?: Submission & { steer: boolean }; finished?: boolean };
};

export const PENDING_DRAFT_PREFIX = 'pending-draft:'; // Matches the workspace's temporary session IDs.
export function bindsPendingDraft(previous: string | undefined, current: string | undefined): boolean {
  return Boolean(previous?.startsWith(PENDING_DRAFT_PREFIX) && current && !current.startsWith(PENDING_DRAFT_PREFIX));
}
export function submittedClear(entry: Editor) {
  const submission = entry.submission;
  const session = entry.prompt.dataset.sessionId;
  if (submission?.cleared && (submission.session === session || bindsPendingDraft(submission.session, session))) return submission;
}

/** Root attributes that change the composer's surface, and prompt and container attributes that gate it. */
export const SURFACE_ATTRIBUTES = ['data-streaming', 'data-theme', 'data-solid-surfaces', 'data-idle-shed', 'data-costly-paint', 'data-vsix', 'data-native-material', 'data-flat-fade'];
export const GATE_ATTRIBUTES = ['open', 'hidden', 'class', 'aria-expanded', 'aria-description', 'aria-describedby', 'disabled', 'readonly', 'data-voice-active', 'data-voice-compact', 'data-caret-park', 'data-session-id', 'placeholder'];
export const GATE_CONTAINERS = ['.workspace', '.main-pane', '.conversation-pane', '#dialog', '#composer-area'];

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

/** Where a running CSS transition of the background ends. Reading the computed style resolves the style change that
 * starts a fade, so WebKit lists its transition by now; mid-fade the sample takes the final fill, not one on the way. */
function backgroundEnd(element: Element): string | undefined {
  for (const animation of element.getAnimations?.() ?? []) {
    const end = (animation as CSSTransition).transitionProperty === 'background-color'
      ? (animation.effect as KeyframeEffect | null)?.getKeyframes().at(-1)?.backgroundColor : undefined;
    if (typeof end === 'string') return end;
  }
}

function* backgroundLayers(element: Element): Generator<Rgba> {
  for (let ancestor: Element | null = element; ancestor; ancestor = ancestor.parentElement) {
    const computed = getComputedStyle(ancestor).backgroundColor;
    const color = parseCssColor(backgroundEnd(ancestor) ?? computed);
    if (color) yield color;
  }
}

/** IPC uses byte-valued RGB channels and normalized alpha. Keep blending in normalized sRGB. */
const nativeColor = ([r, g, b, a]: Rgba): Rgba => [r * 255, g * 255, b * 255, a];

export function sampleStyle(prompt: HTMLTextAreaElement): Style {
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

const fading = (): boolean => document.documentElement.dataset.flatFade !== undefined;

/** Mid flat-look fade (flat-look-fade.ts) the fills are easing. A sample reads where the running transition ends, the
 * final fill, so AppKit gets the new colour once, at the fade's start, and fades to it for `fadeMs`. An engine that
 * cannot list transitions keeps the last colours instead: the caller resamples when `data-flat-fade` goes (one switch,
 * to the final fill, when the fade ends). Under reduced motion CSS swaps the fill at once, and so does the sample. */
export function settledStyle(reducedMotion: MediaQueryList): (prompt: HTMLTextAreaElement) => Style {
  let last: Style | undefined;
  return prompt => {
    if (!last || !fading() || reducedMotion.matches || typeof prompt.getAnimations === 'function') last = sampleStyle(prompt);
    return last;
  };
}

/** How long AppKit fades to new colours while the page fades: `FLAT_FADE_MS`, or 0 under reduced motion. */
export function fadeMs(reducedMotion: MediaQueryList): number | undefined {
  if (fading()) return reducedMotion.matches ? 0 : FLAT_FADE_MS;
}

export const popupOpen = (prompt: HTMLTextAreaElement): boolean => prompt.getAttribute('aria-expanded') === 'true';

export function activationRect(prompt: HTMLTextAreaElement, host: Gate, forcedColors: MediaQueryList): DOMRect | undefined {
  if (!prompt.isConnected || prompt.disabled || prompt.readOnly || document.hidden || prompt.dataset.caretPark
    || forcedColors.matches || host.dictating() || host.ownedElsewhere() || prompt.closest('[hidden], [inert]')) return;
  const rect = prompt.getBoundingClientRect();
  if (!(rect.width >= 20 && rect.height >= 16)) return;
  const css = getComputedStyle(prompt);
  if (css.visibility === 'visible' && css.opacity !== '0') return rect;
}

export function canActivate(prompt: HTMLTextAreaElement, host: Gate, forcedColors: MediaQueryList): boolean {
  return !popupOpen(prompt) && activationRect(prompt, host, forcedColors) !== undefined;
}

/** The prompt's accessibility help: the text of its aria-describedby nodes, else aria-description. When the referenced
 * nodes change, `observer` moves to them (and their parents, which may replace them); `watched` is the last list. */
export function describePrompt(prompt: HTMLTextAreaElement, watched: Element[] | undefined, observer: MutationObserver): { text: string; nodes: Element[] } {
  const ids = prompt.getAttribute('aria-describedby')?.match(/\S+/g) ?? [];
  const nodes = ids.map(id => document.getElementById(id)).filter(node => node !== null);
  if (nodes.length !== watched?.length || nodes.some((node, i) => node !== watched[i])) {
    observer.disconnect();
    for (const node of nodes) {
      observer.observe(node, { subtree: true, childList: true, characterData: true });
      if (node.parentElement) observer.observe(node.parentElement, { childList: true });
    }
  }
  const text = nodes.map(node => node.textContent?.trim()).filter(Boolean).join(' ') || prompt.getAttribute('aria-description')?.trim() || '';
  return { text, nodes };
}

export function webSnapshot(prompt: HTMLTextAreaElement, rev: number): Snapshot {
  return { text: prompt.value, selectionStart: prompt.selectionStart, selectionEnd: prompt.selectionEnd, rev };
}

export function moveFocus(prompt: HTMLTextAreaElement, backwards: boolean): void {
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

/** The workspace host: the live #prompt, what else owns the keyboard, and the existing input and paste paths. */
export function pageHost(submit: Host['submit'], newTask: () => Promise<boolean>, park: Host['park'],
  state: { sessionId: string; drafts: Map<string, string> }, voice: { ownsThread(id: string): boolean }, deleted: ReadonlySet<string>,
  report: (error: unknown) => void, pastePaths?: Host['pastePaths']): Host {
  return {
    prompt: () => document.querySelector<HTMLTextAreaElement>('#prompt'),
    // The handoff card is non-modal (`show()`, up to minutes): the composer stays usable under it.
    ownedElsewhere: () => Boolean(document.querySelector('dialog[open]:not(.computer-handoff), .settings-open, .terminal-maximized, .design-studio-full, .thread-closed, .design-studio-entering, .floating-menu:not(.slash-menu,.file-mention-menu,.agent-updates-popup)')),
    dictating: () => voice.ownsThread(state.sessionId), submit, newTask: () => newTask().catch(report), park,
    onInput: (prompt, isComposing, textChanged) => {
      if (prompt.isConnected) {
        if (textChanged) prompt.dispatchEvent(new InputEvent('input', { bubbles: true, isComposing }));
        else document.dispatchEvent(new Event('selectionchange'));
      } else if (textChanged && prompt.dataset.sessionId && !deleted.has(prompt.dataset.sessionId)) state.drafts.set(prompt.dataset.sessionId, prompt.value);
    },
    paste: prompt => { prompt.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true })); },
    pastePaths,
  };
}
