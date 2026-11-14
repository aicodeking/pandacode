/* Line comments in a diff (docs/line-comments.md): the hooks diff-viewer.ts knows only as
 * DiffReviewHooks (pierre's line selection, the comment cards as line annotations, and the shadow CSS
 * that tints commented lines), the comment fields, and the keyboard path to the line numbers in
 * pierre's shadow roots. Loaded together with the diff engine; the store is review-comments.ts. */
import './review-comments.css';
import { draftKey, MAX_COMMENT_LENGTH, rangeLabel, type Draft, type ReviewSide, type ReviewStore } from './review-comments';
import { announce } from './review-send';
import { clampToGutter, clampToHunk, makeAnchor, patchRows, patchSideLines, reconcileComments, selectionSpan, type DiffSide, type PlacedComment } from './review-anchor';
import type { DiffAnnotation, DiffHunkSpan, DiffLineRange, DiffReviewHooks, DiffReviewHost } from './diff-viewer';
import { isImeKey } from './dom';
import { isMac } from './platform';

const CLOSE_ICON = '<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M4.5 4.5l7 7m0-7l-7 7" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" fill="none"/></svg>';
const SAVE_KEY = isMac ? 'Command-Return' : 'Control-Enter';
/** How to start a comment: the line numbers' tooltip, and the roving one's description. */
const COMMENT_HINT = 'Click to comment · drag or Shift-click for a range';
const KEY_HINT = 'Enter to comment, Shift+Arrow for a range';
/** What a line number says to assistive technology. */
const lineName = (line: number, commented: boolean, prefix = 'Line') => `${prefix} ${line}${commented ? ', commented' : ''}, add comment`;

/* ---------- Comment fields ---------- */

/** The comment (or draft) each field is for: a field drawn again (a repaint, a refetched diff) takes focus back by it. */
const fieldIds = new WeakMap<HTMLTextAreaElement, string>();
/** Focus went to the page (its field was moved or replaced), or `from` is going away with it: the
 * field now drawn for `id` takes focus and caret, and `from`'s text. */
function refocus(id: string, caret: readonly [number, number], from?: HTMLTextAreaElement): void {
  const active = document.activeElement;
  if (!from && active && active !== document.body) return;
  const next = [...document.querySelectorAll<HTMLTextAreaElement>('.rc-field textarea')].find(el => el !== from && fieldIds.get(el) === id);
  if (!next) return;
  if (from) { next.value = from.value; syncSize(next); }
  next.focus({ preventScroll: true });
  next.setSelectionRange(...caret);
}
const syncSize = (area: HTMLTextAreaElement) => { (area.parentElement as HTMLElement).dataset.value = area.value || area.placeholder; };

type FieldActions = {
  label: string; value: string; deleteLabel: string; description: string;
  input(text: string): void;
  /** Leaving the field (blur, or Cmd/Ctrl+Enter or Escape: `byKey`) saves what it holds. */
  leave(text: string, byKey: boolean): void;
  /** ×, pressed from the keyboard when `byKey`. */
  remove(byKey: boolean): void;
  /** A new comment: Tab to its own × is not leaving it, so × can discard it. */
  fresh?: boolean;
};

/**
 * A comment's text, editable in place (no Save or Edit button): leaving the field saves it. One row,
 * growing with its text to three, sized by a hidden copy of the text (`.rc-field::after`).
 */
function commentBody(id: string, actions: FieldActions): HTMLElement {
  const body = document.createElement('div'), field = document.createElement('div'), area = document.createElement('textarea'), remove = document.createElement('button');
  body.className = 'rc-body';
  field.className = 'rc-field';
  Object.assign(area, { rows: 1, dir: 'auto', maxLength: MAX_COMMENT_LENGTH, placeholder: 'Add a comment…', value: actions.value });
  area.setAttribute('aria-label', actions.label);
  area.setAttribute('aria-description', actions.description);
  Object.assign(remove, { type: 'button', className: 'rc-delete', title: actions.deleteLabel, innerHTML: CLOSE_ICON });
  remove.setAttribute('aria-label', actions.deleteLabel);
  field.append(area);
  body.append(field, remove);
  fieldIds.set(area, id);
  syncSize(area);
  let byKey = false;
  area.addEventListener('input', () => { syncSize(area); actions.input(area.value); });
  area.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    const escape = event.key === 'Escape';
    if (!escape && !(event.key === 'Enter' && (event.metaKey || event.ctrlKey))) return;
    event.preventDefault(); event.stopPropagation();
    byKey = true;
    try { area.blur(); } finally { byKey = false; }
  });
  area.addEventListener('blur', event => {
    if (actions.fresh && event.relatedTarget === remove) return;
    const key = byKey;
    // Whether it was left or moved by a repaint is known only once that is done. A field removed
    // with its view is not left: its text stays in the store for the view drawn next.
    queueMicrotask(() => { if (document.activeElement !== area && area.isConnected) actions.leave(area.value, key); });
  });
  // Pressing × keeps focus in the field, so it is not left (and a new comment saved) first. A new
  // comment Tabbed on past its × is left there.
  remove.addEventListener('mousedown', event => event.preventDefault());
  remove.addEventListener('blur', event => { if (actions.fresh && event.relatedTarget !== area) queueMicrotask(() => { if (remove.isConnected) actions.leave(area.value, false); }); });
  remove.addEventListener('click', event => { event.stopPropagation(); actions.remove(event.detail === 0); });
  // Clicks inside never reach line selection or the viewers' own handlers.
  for (const type of ['pointerdown', 'mousedown', 'click'] as const) body.addEventListener(type, event => event.stopPropagation());
  return body;
}

const OUTDATED_HINT = 'Its lines are no longer in this diff; it is added with the code it was written on';
/** A comment's card: an Outdated badge naming its lines (`outdated`) when it is not on them (its group
 * describes it too, for the keyboard and screen readers), then its field. */
function card(label: string, status: string, outdated: string, body: HTMLElement): HTMLElement {
  const el = document.createElement('div'), inner = document.createElement('div');
  el.className = 'rc-thread';
  el.dataset.status = status;
  el.setAttribute('role', 'group');
  el.setAttribute('aria-label', label);
  inner.className = 'rc-card';
  if (outdated) {
    el.setAttribute('aria-description', OUTDATED_HINT);
    const head = document.createElement('div');
    head.className = 'rc-head';
    head.append(Object.assign(document.createElement('span'), { className: 'rc-badge', textContent: `Outdated · ${outdated}`, title: OUTDATED_HINT }));
    inner.append(head);
  }
  inner.append(body);
  el.append(inner);
  return el;
}

function focusEditor(scope: Element | null | undefined): void {
  const area = scope?.querySelector<HTMLTextAreaElement>('.rc-field textarea');
  if (!area || document.activeElement === area) return;
  area.focus({ preventScroll: true });
  area.setSelectionRange(area.value.length, area.value.length);
  area.scrollIntoView({ block: 'nearest' });
}

/* ---------- The diff's hooks ---------- */

const toSide = (side?: DiffSide): ReviewSide => side === 'deletions' ? 'old' : 'new';
const fromSide = (side: ReviewSide): DiffSide => side === 'old' ? 'deletions' : 'additions';
function lineSelectors(side: ReviewSide, from: number, to: number): { numbers: string; lines: string } {
  const numbers: string[] = [], lines: string[] = [];
  for (let n = from; n <= to; n++) {
    numbers.push(side === 'old' ? `[data-line-type="change-deletion"][data-column-number="${n}"]` : `[data-column-number="${n}"]:not([data-line-type="change-deletion"])`);
    lines.push(side === 'old' ? `[data-line-type="change-deletion"][data-line="${n}"]` : `[data-line="${n}"]:not([data-line-type="change-deletion"])`);
  }
  return { numbers: numbers.join(','), lines: lines.join(',') };
}
// Custom properties inherit into the shadow root, so the tints in review-comments.css apply there.
// The line number carries the accent edge and the tint; the code line only a faint one, so added and
// deleted lines keep their green and red. Increase Contrast draws a text-coloured edge; forced
// colours fill the line numbers with Highlight.
const overlay = (tint: string) => `inset 0 0 0 100vmax rgb(var(--accent-rgb) / var(${tint}))`;
function tinted(ranges: { numbers: string; lines: string }[], tint: 'covered' | 'selected'): string {
  const numbers = ranges.map(r => r.numbers).filter(Boolean).join(','), lines = ranges.map(r => r.lines).filter(Boolean).join(',');
  if (!numbers) return '';
  const n = `:is(${numbers})`, cell = overlay(`--rc-tint-${tint}`);
  return `${n}{box-shadow:inset 2px 0 0 var(--accent),${cell}}${n}:focus-visible{box-shadow:inset 4px 0 0 var(--accent),${cell}}:is(${lines}){box-shadow:${overlay(`--rc-diff-tint-${tint}`)}}`
    + `@media (prefers-contrast:more){${n}{box-shadow:inset 3px 0 0 var(--text),${cell}}}`
    + `@media (forced-colors:active){${n}{forced-color-adjust:none;background:Highlight;color:HighlightText}}`;
}
// The line numbers say they take comments: a "+" on hover and keyboard focus (pierre's ::before is the change bar).
const GUTTER_CSS = '[data-column-number]:is(:hover,:focus-visible)::after{content:"+";position:absolute;top:0;bottom:0;left:4px;display:flex;align-items:center;color:var(--accent-ink,var(--accent))}'
  + '[data-column-number]:focus-visible{outline:2px solid var(--focus);outline-offset:-2px}'
  + '@media (forced-colors:active){[data-column-number]:is(:hover,:focus-visible)::after{color:Highlight}}';

/**
 * Line comments for one file's diff in `thread`: its working-tree diff in the Changes view, or with
 * `change` a diff kept apart (comments are told apart by that key): a turn's saved diff (named `turn`
 * in the prompt) or one commit, fixed snapshots whose comments are never looked for again, or with
 * `live` Branch vs base, which follows its code like the working tree's (`note` says what it is).
 */
export function createDiffReview(store: ReviewStore, file: string, patch: string, thread: string, options: { change?: string; turn?: string; note?: string; live?: boolean } = {}): DiffReviewHooks {
  const { change, turn, note } = options, fixed = Boolean(change) && !options.live;
  const key = draftKey(thread, file, change), draftId = `draft\0${key}`;
  // The patch is read only once there is something to place: most diffs never take a comment.
  let read: ReturnType<typeof patchRows> | null = null, parsed: ReturnType<typeof patchSideLines> | null = null;
  const patchOf = () => read ??= patchRows(patch);
  const sides = () => parsed ??= patchSideLines(patchOf().rows);
  let host: DiffReviewHost | undefined, keys: ReturnType<typeof diffKeys> | undefined;
  let placed: PlacedComment[] = [], elements = new Map<string, HTMLElement>(), painted = '';
  const draftOf = () => store.draft(key);
  // Not the text: an edit keeps its card (and focus on its ×, Tabbed to as the edit is saved).
  const keyOf = (item: PlacedComment) => `${item.comment.id}\0${item.startLine}\0${item.endLine}\0${item.outdated}`;
  const draftElKey = () => { const d = draftOf(); return d ? `${draftId}\0${d.side}\0${d.startLine}\0${d.endLine}` : ''; };
  /** What this diff shows: a store change that leaves it alone (another file's comment) redraws nothing. */
  const signature = () => `${draftElKey()}\n${store.forFile(file, change, thread).map(c => `${c.id}\0${c.startLine}\0${c.endLine}\0${c.status}`).join('\n')}`;
  const open = (item: PlacedComment) => !item.outdated;
  /** Says what just happened: in a saved diff's dialog by its status text (the only live region
   * there; the page under it is inert), in the Changes view by the shared live region. */
  const tell = (text: string) => {
    const status = host?.root.closest('dialog')?.querySelector('.rc-send-status');
    if (status) status.textContent = text; else announce(text);
  };

  function commentElement(item: PlacedComment): HTMLElement {
    const { comment } = item, id = comment.id, range = rangeLabel(item.startLine, item.endLine), label = `Comment on ${range}`;
    // Closed from the keyboard, focus goes back to its line number (out of the field when that is not shown).
    const back = (byKey: boolean) => { if (byKey) keys?.focusLine(fromSide(comment.side), item.endLine); };
    const drop = (byKey: boolean) => { store.remove(id, thread); tell('Comment deleted'); back(byKey); };
    const el = card(label, item.outdated ? 'outdated' : 'open', item.outdated ? range : '', commentBody(id, {
      label, deleteLabel: 'Delete comment', value: store.text(id) ?? comment.text,
      description: `${SAVE_KEY}, Escape or leaving the field saves it; emptied, it is deleted. Delete comment deletes it.`,
      input: text => store.setText(id, text),
      leave: (text, byKey) => {
        // No text is no comment: emptied and left, it is deleted.
        if (!text.trim()) { drop(byKey); return; }
        store.update({ id, text }, thread);
        back(byKey);
      },
      remove: drop,
    }));
    el.dataset.rcId = id;
    return el;
  }
  /** The field for a new comment: leaving it (Cmd/Ctrl+Enter too) with text saves it, and the saved
   * comment takes its place in the same paint (Escape too: only × throws typed text away); left empty, or with ×, it goes. */
  function draftElement(draft: Readonly<Draft>): HTMLElement {
    const range = rangeLabel(draft.startLine, draft.endLine);
    const close = (byKey: boolean) => {
      host?.show(null);
      if (byKey) keys?.focusLine(fromSide(draft.side), draft.endLine);
    };
    const save = (text: string, byKey: boolean) => {
      if (store.commit(key, thread, text)) tell(`Comment added on ${range}`);
      else repaint();
      close(byKey);
    };
    const discard = (byKey: boolean) => { store.discard(key, thread); repaint(); close(byKey); };
    const el = card(`New comment on ${range}`, 'draft', '', commentBody(draftId, {
      label: `Comment on ${range}`, deleteLabel: 'Discard comment', value: draft.text,
      description: `${SAVE_KEY}, Escape or leaving the field saves it; left empty, it is discarded. Discard comment throws it away.`,
      input: text => store.setText(key, text),
      leave: save,
      remove: discard,
      fresh: true,
    }));
    el.classList.add('rc-new');
    return el;
  }

  function build(): void {
    placed = [];
    for (const side of ['old', 'new'] as const) {
      const comments = store.forFile(file, change, thread).filter(c => c.side === side);
      if (!comments.length) continue;
      // A saved diff never changes: its comments are where they were written.
      if (fixed) { placed.push(...comments.map(comment => ({ comment, startLine: comment.startLine, endLine: comment.endLine, outdated: false }))); continue; }
      const result = reconcileComments(comments, sides()[side]);
      store.persist(result.updates, thread);
      placed.push(...result.placed);
    }
    const draft = draftOf();
    const next = new Map<string, HTMLElement>();
    for (const item of placed) { const k = keyOf(item); next.set(k, elements.get(k) ?? commentElement(item)); }
    const dk = draftElKey();
    if (draft) next.set(dk, elements.get(dk) ?? draftElement(draft));
    elements = next;
    painted = signature();
  }
  /** Draws the comments again; what had focus keeps it (a field replaced by the repaint: the one drawn for it). */
  function repaint(): void {
    if (!host) return;
    const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const area = active instanceof HTMLTextAreaElement ? active : null;
    const id = area && fieldIds.get(area), caret = area ? [area.selectionStart, area.selectionEnd] as const : [0, 0] as const;
    build();
    host.repaint();
    if (active?.isConnected && document.activeElement !== active) active.focus({ preventScroll: true });
    if (id) refocus(id, caret);
  }
  const inHunks = (hunks: readonly DiffHunkSpan[], side: ReviewSide, line: number) => hunks.some(h => side === 'old' ? line >= h.deletionStart && line < h.deletionStart + h.deletionCount : line >= h.additionStart && line < h.additionStart + h.additionCount);
  /** Whether this hunk group is drawn first (a long patch is drawn in several): it shows what has no line of its own. */
  const first = (hunks: readonly DiffHunkSpan[]) => { const top = patchOf().hunks[0]; return !top || hunks.some(h => h.additionStart === top.newStart && h.deletionStart === top.oldStart); };
  let unsubscribe = () => {};

  const review = {
    annotations(hunks: readonly DiffHunkSpan[]): DiffAnnotation[] {
      const list: DiffAnnotation[] = [], draft = draftOf();
      let top: boolean | undefined;
      // Below its last line, or above the first hunk when that line is not shown (an outdated comment's never is).
      const place = (side: ReviewSide, line: number, outdated: boolean, metadata: string) => {
        if (!outdated && sides()[side][line - 1] !== undefined) { if (inHunks(hunks, side, line)) list.push({ side: fromSide(side), lineNumber: line, metadata }); }
        else if (top ??= first(hunks)) list.push({ side: fromSide(side), lineNumber: 0, metadata });
      };
      for (const item of placed) place(item.comment.side, item.endLine, item.outdated, keyOf(item));
      if (draft) place(draft.side, draft.endLine, false, draftElKey());
      return list;
    },
    render: (k: string) => elements.get(k),
    css(): string {
      const draft = draftOf();
      return GUTTER_CSS + tinted(placed.filter(open).map(p => lineSelectors(p.comment.side, p.startLine, p.endLine)), 'covered')
        + (draft ? tinted([lineSelectors(draft.side, draft.startLine, draft.endLine)], 'selected') : '');
    },
    select(input: DiffLineRange | null): void {
      // A range stops at the edge of the hunk it started in; across deleted and added lines it
      // covers the new-side lines, which pierre is shown. One that is no lines of the patch is dropped.
      const span = input && selectionSpan(patchOf().rows, clampToHunk(patchOf().hunks, input));
      if (!span) { if (input) host?.show(null); return; }
      const { side, startLine, endLine } = span;
      if (input.start !== startLine || input.end !== endLine || toSide(input.side) !== side || toSide(input.endSide ?? input.side) !== side) host?.show({ start: startLine, end: endLine, side: fromSide(side), endSide: fromSide(side) });
      // The same lines again keep the draft (its field holds it); other lines move it, text and all.
      const draft = draftOf();
      if (!draft || draft.side !== side || draft.startLine !== startLine || draft.endLine !== endLine) {
        store.setDraft(key, { file, ...change ? { change } : {}, ...turn ? { turn } : {}, ...note ? { note } : {}, side, startLine, endLine, text: draft?.text ?? '', anchor: makeAnchor(sides()[side], startLine, endLine) });
      }
      repaint();
      requestAnimationFrame(() => focusEditor(elements.get(draftElKey())));
    },
    attach(next: DiffReviewHost) {
      host = next;
      unsubscribe = store.subscribe(() => { if (signature() !== painted) repaint(); });
      build();
      const own = keys = diffKeys(next, {
        clamp: range => clampToGutter(patchOf(), range),
        select: range => review.select(range),
        lineName(side, line) {
          const commented = placed.some(p => open(p) && p.comment.side === toSide(side) && line >= p.startLine && line <= p.endLine);
          return lineName(line, commented, side === 'deletions' ? 'Deleted line' : 'Line');
        },
      });
      return {
        rendered: () => own.placeSoon(),
        detach(): void {
          // A field with focus goes with this diff (a refetch replaced it): the new one takes its text and focus.
          const active = document.activeElement;
          own.stop(); unsubscribe(); host = undefined;
          if (active instanceof HTMLTextAreaElement && next.root.contains(active)) {
            const id = fieldIds.get(active);
            if (id) refocus(id, [active.selectionStart ?? 0, active.selectionEnd ?? 0], active);
          }
        },
      };
    },
  } satisfies DiffReviewHooks;
  return review;
}

/* ---------- Keyboard ---------- */

type KeyReview = {
  /** `range` kept to the hunk it starts in, ending on a line number the diff shows. */
  clamp(range: DiffLineRange): DiffLineRange;
  /** Opens a comment on a range (as pierre's own selection does). */
  select(range: DiffLineRange): void;
  lineName(side: DiffSide, line: number): string;
};
type LineCommand = 'cancel' | 'open' | 'next' | 'previous' | 'first' | 'last';
const COMMANDS: Record<string, LineCommand> = { Escape: 'cancel', Enter: 'open', ' ': 'open', ArrowDown: 'next', ArrowUp: 'previous', Home: 'first', End: 'last' };

/**
 * The keyboard's way to line comments: the line numbers (in pierre's shadow roots) are one Tab stop,
 * a roving tabindex named "Line 12, add comment". Up and Down (Home, End) move, Shift extends a range
 * to the edge of its hunk, Enter or Space opens a comment, Escape drops the range. Nothing is set up
 * until the diff is first used (focus enters it, or a line number is pressed).
 */
function diffKeys(host: DiffReviewHost, review: KeyReview) {
  type Spot = { side: DiffSide; line: number };
  const { root } = host;
  const abort = new AbortController(), signal = abort.signal;
  // `refocusPending`: a line asked for by focusLine takes focus as pierre draws it, until the user moves on.
  // `lineFocused`: a line number has focus, or had it when a redraw (highlighting landing) replaced its row.
  let roving: Spot | null = null, anchor: Spot | null = null, refocusPending = false, lineFocused = false, frame = 0, engaged = false;
  const numbers = () => [...root.querySelectorAll('diffs-container')].flatMap(el => [...el.shadowRoot?.querySelectorAll<HTMLElement>('[data-gutter] [data-column-number]') ?? []]);
  // A diff taking comments is unified (diff-viewer.ts): deleted lines are marked by type.
  const spotOf = (el: HTMLElement): Spot => ({ side: el.dataset.lineType === 'change-deletion' ? 'deletions' : 'additions', line: Number(el.dataset.columnNumber) });
  const at = (spot: Spot, el: HTMLElement) => { const here = spotOf(el); return here.side === spot.side && here.line === spot.line; };
  const numberIn = (event: Event) => { const el = event.composedPath()[0]; return el instanceof HTMLElement ? el.closest<HTMLElement>('[data-column-number]') : null; };
  const range = (from: Spot, to: Spot): DiffLineRange => ({ start: from.line, side: from.side, end: to.line, endSide: to.side });

  /** Puts the Tab stop on the roving number (the first one until there is one), focusing it when asked,
   * or (without scrolling) when a redraw took the focused one away and nothing else has focus. */
  function place(focus: boolean): void {
    const all = numbers();
    if (!all.length) return;
    const found = roving ? all.find(el => at(roving!, el)) : undefined, target = found ?? all[0], spot = spotOf(target);
    const active = document.activeElement;
    const nowhere = !active || active === document.body;
    const asked = refocusPending && Boolean(found) && (nowhere || root.contains(active));
    const lost = lineFocused && nowhere && Boolean(found);
    if (!root.contains(active)) lineFocused = false;
    for (const el of all) if (el !== target && el.hasAttribute('tabindex')) for (const name of ['tabindex', 'role', 'aria-label', 'aria-description']) el.removeAttribute(name);
    target.tabIndex = 0;
    target.setAttribute('role', 'button');
    target.setAttribute('aria-label', review.lineName(spot.side, spot.line));
    target.setAttribute('aria-description', KEY_HINT);
    if (lost || ((focus || asked) && (found || !roving))) {
      target.focus({ preventScroll: true });
      lineFocused = true;
      if (focus || asked) target.scrollIntoView({ block: 'nearest' });
    }
  }
  // Pressing a line number keeps focus in an open comment field, so its blur does not land in the
  // middle of a Shift-click (pierre would lose the range it extends).
  const keepFocus = (event: Event) => { if (numberIn(event)) event.preventDefault(); };
  root.addEventListener('pointerdown', keepFocus, { capture: true, signal });
  root.addEventListener('mousedown', keepFocus, { capture: true, signal });
  root.addEventListener('keydown', event => {
    const el = numberIn(event);
    const command = el && !event.altKey && !event.metaKey && !event.ctrlKey ? COMMANDS[event.key] : undefined;
    if (!el || !command || ((command === 'cancel' || command === 'open') && isImeKey(event))) return;
    refocusPending = false;
    const here = spotOf(el);
    if (command === 'cancel') {
      if (!anchor) return;
      event.preventDefault(); event.stopPropagation();
      anchor = null; host.show(null);
      return;
    }
    event.preventDefault();
    if (command === 'open') {
      const from = anchor ?? here;
      anchor = null; roving = here; lineFocused = false;
      review.select(range(from, here));
      return;
    }
    const all = numbers(), index = all.indexOf(el);
    const to = command === 'next' ? all[index + 1] : command === 'previous' ? all[index - 1] : command === 'first' ? all[0] : all.at(-1);
    if (!to) return;
    let target = to;
    if (event.shiftKey) {
      const from = anchor ??= here;
      // A range stays in the hunk it started in: it stops at the hunk's edge.
      const kept = review.clamp(range(from, spotOf(to)));
      const end: Spot = { side: kept.endSide ?? kept.side ?? 'additions', line: kept.end };
      target = all.find(other => at(end, other)) ?? el;
      host.show(range(from, spotOf(target)));
    } else if (anchor) { anchor = null; host.show(null); }
    roving = spotOf(target);
    place(true);
  }, { signal });
  root.addEventListener('pointerdown', event => {
    const el = numberIn(event);
    if (!el) return;
    roving = spotOf(el); anchor = null; refocusPending = lineFocused = false; engaged = true;
    place(false);
  }, { signal });
  root.addEventListener('focusin', event => {
    const el = numberIn(event), onNumber = Boolean(el);
    lineFocused = onNumber;
    if (el) roving = spotOf(el);
    // Focus going anywhere else in the diff drops a line asked for by focusLine.
    if (!onNumber) refocusPending = false;
    // Focus entering the diff puts the Tab stop on the line numbers.
    if (!engaged) { engaged = true; place(false); }
    // A focused line number draws its own ring, so the diff's shared one stays off (changes-view.css).
    root.toggleAttribute('data-line-focus', onNumber);
  }, { signal });
  root.addEventListener('focusout', event => {
    root.removeAttribute('data-line-focus');
    if (event.relatedTarget instanceof Node && !root.contains(event.relatedTarget)) refocusPending = false;
    // Left by the user, the number is still in the diff; whether a redraw removed it is known only once that is done.
    const el = numberIn(event);
    if (el) queueMicrotask(() => { if (el.isConnected && !numbers().some(other => other.matches(':focus'))) lineFocused = false; });
  }, { signal });
  // The tooltip is set as a number is first pointed at, not on every row up front.
  root.addEventListener('pointerover', event => { const el = numberIn(event); if (el && !el.title) el.title = COMMENT_HINT; }, { signal });
  return {
    /** After pierre draws: once a frame, however many renderers drew. */
    placeSoon(): void { if (engaged && !frame && !signal.aborted) frame = requestAnimationFrame(() => { frame = 0; place(false); }); },
    /** Focus goes back to a line number once pierre has drawn it (a comment closed from the keyboard). */
    focusLine(side: DiffSide, line: number): void {
      roving = { side, line }; refocusPending = true; engaged = true;
      place(false);
      this.placeSoon();
    },
    stop(): void { abort.abort(); cancelAnimationFrame(frame); },
  };
}
