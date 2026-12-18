/* Pure text helpers for the native composer (native-composer.ts): the edit between two drafts, rebasing one editor's
 * edit onto the other's draft, and placing keys WebKit delivers after AppKit took over. Offsets are UTF-16, like both
 * editors. */

export type Snapshot = { text: string; selectionStart: number; selectionEnd: number; rev: number;
  /** Local diff hint when the user moved the caret after a pending edit. Never used for positioning the editor. */
  editCaret?: number };
export type Edit = { start: number; end: number; text: string };
export type SelectedRange = Pick<Edit, 'start' | 'end'>;
/** WebKit's caret when AppKit took over. AppKit text typed there goes after `start` and `end` (keys WebKit still
 * delivers were typed first) and before `next`, where WebKit's own text after its caret resumes. */
export type Late = { start: number; end: number; next: number; selectionReplaced?: boolean };

/** How long WebKit may go without delivering a key it queued before the takeover before its queue counts as drained. */
export const LATE_KEY_MS = 1_000;

export function textEdit(base: string, snapshot: Snapshot, selected?: SelectedRange, sameTextEdited = false): Edit {
  const { text, editCaret } = snapshot;
  const selectionStart = editCaret ?? snapshot.selectionStart, selectionEnd = editCaret ?? snapshot.selectionEnd;
  // A minimal diff loses the inserted 'b' when typing 'b' over 'bc', or an identical replacement of the selection.
  // Prefer the actual selection when both the surrounding text and the resulting caret match a replacement.
  if (selected && (text !== base || sameTextEdited) && selectionStart === selectionEnd
    && selectionStart === selected.end + text.length - base.length && selectionStart >= selected.start
    && text.startsWith(base.slice(0, selected.start)) && text.endsWith(base.slice(selected.end))) {
    return { start: selected.start, end: selected.end, text: text.slice(selected.start, selectionStart) };
  }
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
export function shiftOffset(offset: number, edit: Edit): number {
  if (offset <= edit.start) return offset;
  return offset >= edit.end ? offset + edit.text.length - (edit.end - edit.start) : edit.start;
}

export function spliceSnapshot(snapshot: Snapshot, start: number, end: number, text: string): Snapshot {
  const shift = (offset: number) => offset < start ? offset : Math.max(start, offset - (end - start)) + text.length;
  return { text: snapshot.text.slice(0, start) + text + snapshot.text.slice(end),
    selectionStart: shift(snapshot.selectionStart), selectionEnd: shift(snapshot.selectionEnd), rev: snapshot.rev };
}

/** Rebase `rebased`'s change onto the draft `onto`, keeping `onto`'s selection. Where the two changes meet, the
 * rebased one goes first if it was typed first (`rebasedFirst`), else after `onto`'s. */
export function mergeHandoff(base: string, rebased: Snapshot, onto: Snapshot, rebasedFirst = true, selected?: SelectedRange,
  rebasedEdited = false, ontoEdited = false): Snapshot {
  if (base === rebased.text && !rebasedEdited) return onto;
  const first = textEdit(base, rebased, selected, rebasedEdited), second = textEdit(base, onto, selected, ontoEdited);
  if (first.start === first.end && !first.text) return onto;
  if (first.end < second.start || first.end === second.start && (rebasedFirst || first.start < first.end)) {
    return spliceSnapshot(onto, first.start, first.end, first.text);
  }
  const offset = second.text.length - (second.end - second.start);
  if (second.end <= first.start && second.start < first.start) {
    return spliceSnapshot(onto, first.start + offset, first.end + offset, first.text);
  }
  // Overlapping replacements keep both insertions in typing order and remove the union of the old ranges.
  const end = second.start + second.text.length, tailEnd = Math.max(end, first.end + offset);
  const head = Math.min(first.start, second.start);
  if (!rebasedFirst) return spliceSnapshot(spliceSnapshot(onto, end, tailEnd, first.text), head, second.start, '');
  return spliceSnapshot(spliceSnapshot(onto, end, tailEnd, ''), head, second.start, first.text);
}

/** AppKit's last text (`native`) merged with the page's (`web`) when AppKit lets go. With a hide snapshot (`atHide`),
 * page edits from before the hide meet AppKit's last keys by `pageFirst` (see `editsFirst` below), and
 * edits WebKit made since the hide follow them, its caret staying where the user is now typing. Without one, a pending
 * activation or IME write (`held`) is rebased onto AppKit's text, else AppKit's edit onto the page's. */
export function detachMerge(base: string, native: Snapshot, web: Snapshot, atHide: Snapshot | undefined, pageFirst: boolean, held: boolean,
  selected?: SelectedRange, webEdited = false, nativeEdited = false): Snapshot {
  if (atHide) {
    const older = atHide.text === base && !webEdited ? native
      : mergeHandoff(base, atHide, native, pageFirst, selected, webEdited, nativeEdited);
    const edited = web.text !== atHide.text || web.selectionStart !== atHide.selectionStart || web.selectionEnd !== atHide.selectionEnd;
    if (!edited) return older;
    const hideSelected = atHide.text === base && !webEdited && atHide.selectionStart < atHide.selectionEnd
      ? { start: atHide.selectionStart, end: atHide.selectionEnd } : undefined;
    return mergeHandoff(atHide.text, older, web, true, hideSelected, Boolean(hideSelected && nativeEdited));
  }
  if (web.text === base && !webEdited) return native;
  return held ? mergeHandoff(base, web, native, pageFirst, selected, webEdited, nativeEdited)
    : mergeHandoff(base, native, web, !pageFirst, selected, nativeEdited, webEdited);
}

export function removeSubmittedText(submitted: { text: string; rev: number }, native: Snapshot): Snapshot {
  if (native.rev <= submitted.rev) return { text: '', selectionStart: 0, selectionEnd: 0, rev: native.rev };
  return native.text.startsWith(submitted.text) ? spliceSnapshot(native, 0, submitted.text.length, '') : native;
}

/** Where a page edit and unmirrored AppKit keys meet at one offset, the page edit goes first only if it came first
 * (`pageFirst`): keys WebKit took before AppKit had the keyboard (during the takeover, or delivered late), a whole-value
 * write that replaces or restores the draft (composer-restore.ts; while the takeover is open, any whole-value write)
 * and a ⌘N kept draft (`keepDraftSelection`). A write that only appends to the draft (a quote, a report) and text
 * inserted with setRangeText or execCommand (attachment names, mentions) go after the keys AppKit already has, even
 * during the takeover, so they never split the word being typed. */
export function editsFirst(entry: { pageFirst?: boolean; activation?: { keepDraftSelection?: boolean } }, activation = entry.activation): boolean {
  return Boolean(entry.pageFirst || activation?.keepDraftSelection);
}

/** Carries WebKit's takeover caret through an AppKit edit mirrored into the textarea. */
export function shiftLate(late: Late, edit: Edit): Late {
  const { next } = late, delta = edit.text.length - (edit.end - edit.start);
  // AppKit already consumed the selection. Keep all its new text after WebKit's queued keys.
  if (late.start < late.end && edit.start === late.start && edit.end === late.end) {
    return { start: late.start, end: late.start, next: next + delta, selectionReplaced: true };
  }
  return { ...late, start: shiftOffset(late.start, edit), end: shiftOffset(late.end, edit),
    next: next < edit.start ? next : next >= edit.end ? next + delta : edit.start + edit.text.length };
}

const graphemes = new Intl.Segmenter(undefined, { granularity: 'grapheme' });
const words = new Intl.Segmenter(undefined, { granularity: 'word' });
const graphemeStart = (text: string, offset: number): number => offset > 0 ? graphemes.segment(text).containing(offset - 1)!.index : 0;
function graphemeEnd(text: string, offset: number): number {
  const segment = graphemes.segment(text).containing(offset);
  return segment ? segment.index + segment.segment.length : offset;
}
/** Option+Backspace: back over spaces and punctuation, then over the word before them. */
function wordStart(text: string, offset: number): number {
  let start = 0;
  for (const segment of words.segment(text.slice(0, offset))) if (segment.isWordLike) start = segment.index;
  return start;
}
function wordEnd(text: string, offset: number): number {
  for (const segment of words.segment(text.slice(offset))) {
    if (segment.isWordLike) return offset + segment.index + segment.segment.length;
  }
  return text.length;
}

/** The edit a key WebKit queued before the takeover makes in `text` at its own caret `late`, never at the mirrored AppKit
 * caret, with the caret after it. Pasted and replacement text (`data`) goes there like typed text. `undefined`: not a
 * key edit; WebKit applies it like any page edit. That includes a cut: WebKit copied the textarea selection it deletes,
 * so the deletion stays where the clipboard text came from. `null`: a deletion it cannot place, dropped rather than
 * erasing AppKit's keys. A line needs layout to find, applying it at the textarea caret would erase the AppKit keys on
 * that line, and a cancelled kill (Control-K) never reaches the kill ring, so the line stays on screen untouched. */
export function placeLateKey(text: string, late: Late, inputType: string, data: string | null): { edit: Edit; late: Late } | null | undefined {
  const start = Math.min(late.start, text.length), end = Math.min(Math.max(late.end, start), text.length);
  const next = Math.min(Math.max(late.next, end), text.length), collapsed = start === end;
  const range = (from: number, to: number) => ({ edit: { start: from, end: to, text: '' }, late: { start, end, next } });
  if (collapsed && inputType === 'deleteContentForward') return range(next, graphemeEnd(text, next));
  if (collapsed && inputType === 'deleteWordForward') return range(next, wordEnd(text, next));
  // The textarea stores line breaks as LF, so the caret math must too.
  const insert = /^insert(Text|FromPaste|ReplacementText)$/.test(inputType) ? data?.replace(/\r\n?/g, '\n') || undefined
    : /^insert(LineBreak|Paragraph)$/.test(inputType) ? '\n' : /^delete(Content|Word)(Backward|Forward)$/.test(inputType) ? '' : undefined;
  if (insert === undefined) return /^delete(?!ByCut$)/.test(inputType) ? null : undefined;
  const from = !collapsed || insert ? start : inputType === 'deleteWordBackward' ? wordStart(text, start) : graphemeStart(text, start);
  const caret = from + insert.length;
  return { edit: { start: from, end, text: insert }, late: { start: caret, end: caret, next: next + caret - end } };
}
