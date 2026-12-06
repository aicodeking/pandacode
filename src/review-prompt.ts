/* What Add to message puts in the composer for line comments (docs/line-comments.md § Prompt).
 * Imported only by review-send.ts, so it loads with the Add button, never in the main chunk. */
import { rangeLabel, type ReviewComment } from './review-comments.ts';

export const SUMMARY_REQUEST = 'End your reply with a numbered list: one short item responding to each comment, in the same order.';
/** What the prompt says of a comment on a turn's saved diff. */
const savedDiffNote = (turn?: string): string => turn ? `in the saved diff of the turn from ${turn}` : "in a turn's saved diff";

/** The code a comment was written on: blank edge lines dropped, dedented. */
function quotedCode(text: string): string[] {
  const lines = text.split('\n').map(line => line.trimEnd());
  while (lines.length && !lines[0]) lines.shift();
  while (lines.length && !lines.at(-1)) lines.pop();
  const indent = Math.min(...lines.filter(Boolean).map(line => line.length - line.trimStart().length));
  return lines.map(line => line.slice(Number.isFinite(indent) ? indent : 0));
}

/**
 * The text Add puts in the composer: each comment's file, lines and text, then SUMMARY_REQUEST.
 * Every comment quotes the code it was written on, for lines that have since moved or are gone.
 */
export function reviewPrompt(comments: readonly ReviewComment[]): string {
  if (!comments.length) return '';
  const items = comments.map((c, i) => {
    const notes = [c.note ?? (c.change ? savedDiffNote(c.turn) : ''), c.side === 'old' ? 'deleted lines' : '', c.status === 'outdated' ? 'no longer in the diff as written' : ''].filter(Boolean);
    const head = `${i + 1}. ${c.file}, ${rangeLabel(c.startLine, c.endLine)}${notes.length ? ` (${notes.join('; ')})` : ''}`;
    const body = c.text.trim().split('\n').map(line => `   ${line}`.trimEnd());
    const code = quotedCode(c.anchor.text);
    return [head, ...body, ...code.length ? ['   Written on:', ...code.map(line => `      ${line}`.trimEnd())] : []].join('\n');
  });
  return `${items.join('\n\n')}\n\n${SUMMARY_REQUEST}`;
}
