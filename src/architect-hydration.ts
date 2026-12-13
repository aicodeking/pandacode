/* Full text for lean team snapshots (architect.ts). First-paint and event snapshots cut oversized worker fields; the
 * panel reads the saved team whole with `architect_get` when it shows one, and setup reads it before editing guidance. */
import { call } from './bridge';
import type { TeamSnapshot, TeamWorker } from './architect-types';
import type { Message, MessagePage } from './types';

/** A mirror's host cut text, files or rows of its reply to fit. */
export const teamCut = (team: TeamSnapshot & { truncated?: boolean; workersTruncated?: boolean }) =>
  Boolean(team.truncated || team.workersTruncated || team.workers.some(worker => worker.filesTruncated));
/** Lean first-paint and event snapshots cut oversized worker fields with this suffix (`architect_get` returns full text). */
export const TRUNCATED_SUFFIX = '\n[Truncated]';
export const isTruncatedText = (text?: string | null): boolean => Boolean(text?.endsWith(TRUNCATED_SUFFIX));
export const workerNeedsHydration = (worker?: TeamWorker | null): boolean => Boolean(
  worker && (
    Boolean(worker.filesTruncated)
    || isTruncatedText(worker.assignment)
    || isTruncatedText(worker.summary)
    || isTruncatedText(worker.error)
    || isTruncatedText(worker.note)
    || isTruncatedText(worker.checkpoint?.summary)
    || isTruncatedText(worker.checkpoint?.nextSteps)
    || isTruncatedText(worker.checkpoint?.blocker)
  ),
);
export const guidanceCut = (team?: TeamSnapshot | null): boolean => isTruncatedText(team?.config.leadGuidance) || isTruncatedText(team?.pendingSetup?.config.leadGuidance);
export const teamNeedsHydration = (team: TeamSnapshot): boolean => isTruncatedText(team.error) || isTruncatedText(team.summary)
  || isTruncatedText(team.leadFailure?.error) || guidanceCut(team) || team.workers.some(workerNeedsHydration);
/** `lean` with each cut field replaced by `full`'s text when that text is the one the preview cut (it starts with the
 *  preview), so a newer lean snapshot keeps already-read detail. `missing`: a cut field had no matching full text. */
export function borrowFullText(lean: TeamSnapshot, full: TeamSnapshot): { team: TeamSnapshot; missing: boolean } {
  let missing = false, borrowed = false;
  const text = <T extends string | null | undefined>(cut: T, whole?: string | null): T => {
    if (!cut || !isTruncatedText(cut)) return cut;
    if (whole != null && whole.length >= cut.length && whole.startsWith(cut.slice(0, -TRUNCATED_SUFFIX.length))) { borrowed ||= whole !== cut; return whole as T; }
    missing = true; return cut;
  };
  const files = (cut: TeamWorker, whole?: TeamWorker): Pick<TeamWorker, 'files' | 'filesTruncated'> => {
    if (!cut.filesTruncated) return { files: cut.files, filesTruncated: cut.filesTruncated };
    const matches = whole && !whole.filesTruncated && cut.files.length <= whole.files.length
      && cut.files.every((file, index) => file === whole.files[index] || (isTruncatedText(file) && text(file, whole.files[index]) === whole.files[index]));
    if (!matches) { missing = true; return { files: cut.files, filesTruncated: true }; }
    borrowed = true; return { files: whole.files, filesTruncated: false };
  };
  const workers = lean.workers.map(worker => {
    if (!workerNeedsHydration(worker)) return worker;
    const whole = full.workers.find(member => member.id === worker.id && member.sessionId === worker.sessionId);
    const checkpoint = worker.checkpoint && { ...worker.checkpoint, summary: text(worker.checkpoint.summary, whole?.checkpoint?.summary), nextSteps: text(worker.checkpoint.nextSteps, whole?.checkpoint?.nextSteps), blocker: text(worker.checkpoint.blocker, whole?.checkpoint?.blocker) };
    return { ...worker, assignment: text(worker.assignment, whole?.assignment), summary: text(worker.summary, whole?.summary), error: text(worker.error, whole?.error), note: text(worker.note, whole?.note), checkpoint, ...files(worker, whole) };
  });
  const team: TeamSnapshot = { ...lean, workers, error: text(lean.error, full.error), summary: text(lean.summary, full.summary),
    leadFailure: lean.leadFailure && { ...lean.leadFailure, error: text(lean.leadFailure.error, full.leadFailure?.error) },
    config: { ...lean.config, leadGuidance: text(lean.config.leadGuidance, full.config.leadGuidance) },
    pendingSetup: lean.pendingSetup && { ...lean.pendingSetup, config: { ...lean.pendingSetup.config, leadGuidance: text(lean.pendingSetup.config.leadGuidance, full.pendingSetup?.config.leadGuidance) } } };
  return { team: borrowed ? team : lean, missing };
}
/** Teams `fullSetupTeam` read whole: their guidance is authoritative. */
export const fullSetupTeams = new WeakSet<TeamSnapshot>();
/** Setup edits and saves back the lead guidance: a lean snapshot's cut guidance is replaced by the saved full text. */
export async function fullSetupTeam<T extends { team: TeamSnapshot | null }>(options: T): Promise<T> {
  const team = options.team;
  if (!team || !guidanceCut(team)) return options;
  const full = await call<TeamSnapshot | null>('architect_get', { attended: true, sessionId: team.sessionId }).catch(() => null);
  if (full?.sessionId !== team.sessionId || full.revision < team.revision) return options;
  fullSetupTeams.add(full);
  return { ...options, team: full };
}

/** Guidance a lean snapshot cut (no authoritative full read replaced it) is never saved back, by Apply setup or as a
 *  team profile, while its cut marker remains; replacing that text, a reset or a picked profile clears it, and Use a
 *  single agent saves no guidance. Guidance read in full is the user's own, even when it ends like a cut. */
export function leanGuidanceCheck(team: TeamSnapshot | null, source: TeamSnapshot['config'] | undefined, guidance: string | null | undefined): (guidance?: string | null) => string | null {
  const leanGuidance = Boolean(team && source === (team.pendingSetup?.config ?? team.config) && !fullSetupTeams.has(team) && isTruncatedText(guidance));
  return next => leanGuidance && next?.includes(TRUNCATED_SUFFIX) ? 'The lead guidance did not load in full. Close and reopen setup, or replace the cut text, before saving.' : null;
}

/** What `TeamHydration` reads from and writes to the panel (ArchitectView). */
export interface HydrationHost {
  team(): TeamSnapshot | null;
  taskId(): string;
  panel(): HTMLElement | undefined;
  remote(sessionId: string): boolean;
  /** Shows `team` in place of the current one and repaints. */
  show(team: TeamSnapshot): void;
}

/** The panel's full-text reads: one `architect_get` at a time, and full text kept across newer lean snapshots. */
export class TeamHydration {
  private hydratedRevision = -1;
  /** Snapshots that carry full text borrowed from an older revision: shown at once, then checked by `architect_get`. */
  private unverified = new WeakSet<TeamSnapshot>();
  /** The one `architect_get` in flight; `again` when a newer revision arrived during it. */
  private hydrating?: { panel: HTMLElement; revision: number; again: boolean };
  constructor(private host: HydrationHost) {}
  reset(): void { this.hydratedRevision = -1; this.hydrating = undefined; }
  prefer(incoming: TeamSnapshot): TeamSnapshot {
    // The composer and native events can still supply the lean snapshot after the panel hydrates it.
    const current = this.host.team();
    if (!current || current === incoming || current.sessionId !== incoming.sessionId) return incoming;
    if (current.revision > incoming.revision) return current;
    // A mirror's host cut its own reply: it keeps that reply whole, with its notice.
    if (!teamNeedsHydration(incoming) || this.host.remote(incoming.sessionId)) return incoming;
    const { team, missing } = borrowFullText(incoming, current);
    const stale = current.revision < incoming.revision || this.unverified.has(current);
    if (!stale && !missing) return current;
    if (stale && team !== incoming) this.unverified.add(team);
    return team;
  }
  /** Hydrates full untruncated worker text on demand via `architect_get` when a lean snapshot cut large fields. */
  async hydrate(): Promise<void> {
    const host = this.host, team = host.team(), taskId = host.taskId(), panel = host.panel();
    if (!team || !taskId || !panel || host.remote(taskId)) return;
    if (!this.unverified.has(team) && !teamNeedsHydration(team)) return;
    if (this.hydratedRevision >= team.revision) return;
    // One read at a time, however fast revisions arrive: those that land during it ask for one more read after it.
    if (this.hydrating?.panel === panel) { if (this.hydrating.revision < team.revision) this.hydrating.again = true; return; }
    const request = this.hydrating = { panel, revision: team.revision, again: false };
    try {
      const full = await call<TeamSnapshot | null>('architect_get', { attended: true, sessionId: taskId });
      const shown = host.team();
      if (!full || full.sessionId !== taskId || host.taskId() !== taskId || host.panel() !== panel || this.hydrating !== request || !shown) return;
      if (full.revision >= shown.revision) {
        this.hydratedRevision = full.revision;
        // The saved team is authoritative: nothing borrowed from an older revision may replace its text.
        host.show(full);
        return;
      }
      // Older than what is shown: it never replaces it, and lends only the text the newer preview cut from it.
      const { team: borrowed } = borrowFullText(shown, full);
      if (borrowed !== shown) { this.unverified.add(borrowed); host.show(borrowed); }
    } catch { /* keep the bounded preview if full read fails */ }
    finally {
      if (this.hydrating === request) {
        this.hydrating = undefined;
        if (request.again) void this.hydrate();
      }
    }
  }
}

// An open worker transcript keeps a bounded window of messages in memory and the DOM.
const WINDOW_MESSAGES = 200, WINDOW_CHARS = 2_000_000;
/** Drops the newest messages after paging back (`older`), else the oldest, until the window fits; whether any went. */
export function trimHistoryWindow(messages: Map<number, Message>, older: boolean): boolean {
  const ids = [...messages.keys()].sort((a, b) => a - b);
  let chars = 0, dropped = false; for (const message of messages.values()) chars += message.content.length;
  while (ids.length > 1 && (ids.length > WINDOW_MESSAGES || chars > WINDOW_CHARS)) {
    const id = older ? ids.pop()! : ids.shift()!;
    chars -= messages.get(id)!.content.length; messages.delete(id);
    dropped = true;
  }
  return dropped;
}

/** A completed worker can persist more than one page between refreshes. Fills the gap between `page` and `newest` (the
 *  newest message already read) from older pages before merging, without discarding scrollback already read. Undefined
 *  when the worker detail moved on (`current`) meanwhile. */
export async function fillHistoryGap(command: string, worker: { sessionId: string; workerId: string }, page: MessagePage, newest: number | undefined, current: () => boolean): Promise<MessagePage | undefined> {
  let first = page.messages[0]?.id;
  while (newest !== undefined && first !== undefined && first > newest && page.hasOlder) {
    const gap = await call<MessagePage>(command, { ...worker, beforeId: first });
    if (!current()) return undefined;
    if (!gap.messages.length || gap.messages[0].id >= first) break;
    page.messages = [...gap.messages, ...page.messages]; page.hasOlder = gap.hasOlder; first = page.messages[0].id;
  }
  return page;
}
