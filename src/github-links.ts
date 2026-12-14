import { escape, icon } from './dom';
import type { Session } from './types';

/* The small GitHub pieces the shell draws on its first frame (link chips, the on/off switch, `#123` references), kept
 * apart from src/github.ts and src/worktrees.ts so those load only when their menus, dialogs or panels are used. */

export const GITHUB_STORAGE_KEY = 'pandacode.github';
export const MAX_REFERENCES = 5;

export function githubEnabled(): boolean {
  try { return localStorage.getItem(GITHUB_STORAGE_KEY) !== 'off'; } catch { return true; }
}

/** `#123` references in a message, in order, deduplicated and bounded. */
export function referenceNumbers(text: string): number[] {
  const numbers: number[] = [];
  for (const match of text.matchAll(/(?:^|[\s(\[,;:])#(\d{1,7})(?![\w-])/g)) {
    const number = Number(match[1]);
    if (number > 0 && !numbers.includes(number)) numbers.push(number);
    if (numbers.length === MAX_REFERENCES) break;
  }
  return numbers;
}

/** A linked issue or pull request. With a task, a pull request opens in the inspector; otherwise on GitHub. Hidden while the integration is off. */
export function linkChip(link: NonNullable<Session['issue']>, sessionId?: string): string {
  if (!githubEnabled()) return '';
  const label = link.kind === 'pull' ? `PR #${link.number}` : `#${link.number}`;
  const action = link.kind === 'pull' && sessionId ? `data-action="open-pull" data-session-id="${escape(sessionId)}"` : `data-action="open-url" data-url="${escape(link.url)}"`;
  return `<button type="button" class="link-chip link-chip-${escape(link.state || 'open')}" ${action} title="${escape(link.title)}" aria-label="${escape(`${link.kind === 'pull' ? 'Pull request' : 'Issue'} ${link.number}: ${link.title} (${link.state})`)}">${icon(link.kind === 'pull' ? 'pull' : 'issue')}<span>${label}</span><span class="link-chip-state">${escape(link.state || 'open')}</span></button>`;
}
