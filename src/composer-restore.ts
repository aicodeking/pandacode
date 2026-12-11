/**
 * Restoring rejected sends to the composer. A committed send clears its draft at once, so newer typing may already be
 * there when a send fails: the failed draft comes back before that text (after any earlier rejected drafts), in the
 * order the drafts were written, and each rejected send restores its own copy. Submission order lives in `createDraftRestoreLedger` (response-handoff.ts).
 */

export interface RestoredDraft {
  /** The composer text with the rejected draft restored. */
  readonly text: string;
  /** Where the draft went in: text at or after this offset moved by the restored length. */
  readonly at: number;
}

/** The textarea surface `applyRestoredDraft` needs. */
export interface DraftField {
  value: string; selectionStart: number; selectionEnd: number; selectionDirection: 'forward' | 'backward' | 'none';
  setSelectionRange(start: number, end: number, direction?: 'forward' | 'backward' | 'none'): void;
}

/** Writes a restored draft into the shown field, keeping its selection on the same text. */
export function applyRestoredDraft(field: DraftField, current: string, restored: string, at: number): void {
  const offset = restored.length - current.length, shift = (position: number) => position >= at ? position + offset : position;
  const start = shift(field.selectionStart), end = shift(field.selectionEnd), direction = field.selectionDirection;
  if (field.value !== restored) field.value = restored;
  field.setSelectionRange(start, end, direction);
}
