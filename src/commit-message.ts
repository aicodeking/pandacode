/** Settings → Git: which agent writes commit messages, and what it reads.
 *
 * The preference is this window's own (like the other simple settings): the agent
 * runs through the same CLI the app already knows, so nothing native has to store it.
 */
import type { ProviderId } from './types';

const KEY = 'pandacode.commitMessage';
const SCOPE_KEY = 'pandacode.commitMessageUnstaged';

/** Agents whose CLI answers one prompt in print mode, read-only; the picker offers
 *  exactly these. `src-tauri/src/commit_message.rs` holds the same list. */
export const COMMIT_PROVIDERS: readonly ProviderId[] = ['claude', 'codex', 'opencode', 'antigravity', 'glm', 'mimo', 'alibaba'];

export interface CommitMessageChoice {
  provider: ProviderId;
  /** The agent's own model id; '' asks the CLI for its default. */
  model: string;
}

export function supportsCommitMessages(id: ProviderId): boolean {
  return COMMIT_PROVIDERS.includes(id);
}

/** The saved choice, or null while the default agent still writes it. */
export function readChoice(): CommitMessageChoice | null {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (value && typeof value.provider === 'string' && supportsCommitMessages(value.provider)) {
      return { provider: value.provider, model: typeof value.model === 'string' ? value.model : '' };
    }
  } catch { /* Unreadable: the default agent writes it. */ }
  return null;
}

export function writeChoice(choice: CommitMessageChoice): void {
  try { localStorage.setItem(KEY, JSON.stringify(choice)); } catch { /* Kept for this window only. */ }
}

/** Reads the whole working tree, not just the index. Off by default: the commit bar
 *  commits what is staged, so that is what the message describes. */
export function includeUnstaged(): boolean {
  try { return localStorage.getItem(SCOPE_KEY) === 'true'; } catch { return false; }
}

export function setIncludeUnstaged(on: boolean): void {
  try { localStorage.setItem(SCOPE_KEY, String(on)); } catch { /* Kept for this window only. */ }
}
