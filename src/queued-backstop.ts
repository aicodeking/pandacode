/** A backstop for queued rows the workers panel renders but never hears about again.
 *
 * Event-driven `architect-event` snapshots stay the primary update path: this only fires when a rendered row has been
 * queued for longer than the threshold with no snapshot event in between (a missed event), so a stale `Queued` badge
 * is refetched instead of shown forever. No polling while no queued rows render, and exactly one refetch per stale
 * episode: after firing, only a queue-free snapshot re-arms it. The backend is untouched.
 */

/** How long a rendered row may stay queued, with no snapshot event, before one refetch fires. */
export const QUEUED_BACKSTOP_MS = 90_000;

/** The only worker fields the backstop reads. */
export interface QueuedWorkerLike {
  status: string;
  createdAt: number;
  abandoned?: boolean;
}

const isStaleQueued = (worker: QueuedWorkerLike, now: number, thresholdMs: number): boolean =>
  !worker.abandoned && worker.status === 'queued' && now - worker.createdAt >= thresholdMs;

/** One-shot stale-queue detector with an injectable clock (fake timers in tests). */
export class QueuedBackstop {
  private lastEventAt: number | null = null;
  private fired = false;
  private readonly now: () => number;
  private readonly thresholdMs: number;
  constructor(now: () => number = Date.now, thresholdMs: number = QUEUED_BACKSTOP_MS) {
    this.now = now;
    this.thresholdMs = thresholdMs;
  }

  /** Record a rendered snapshot (every paint, including the refetch result): a fresh event restarts the silence
   *  clock, and a snapshot with no queued rows re-arms the one-shot. */
  noteSnapshot(workers: QueuedWorkerLike[]): void {
    this.lastEventAt = this.now();
    if (!workers.some(worker => !worker.abandoned && worker.status === 'queued')) this.fired = false;
  }

  /** True once, when a rendered row has been queued past the threshold with no event since: the caller refetches. */
  due(workers: QueuedWorkerLike[]): boolean {
    if (this.fired || this.lastEventAt === null) return false;
    const now = this.now();
    if (now - this.lastEventAt < this.thresholdMs) return false;
    if (!workers.some(worker => isStaleQueued(worker, now, this.thresholdMs))) return false;
    this.fired = true;
    return true;
  }

  /** Milliseconds until `due` could turn true, or null when no queued row is watched (no timer needed). */
  msUntilDue(workers: QueuedWorkerLike[]): number | null {
    if (this.fired || this.lastEventAt === null) return null;
    const queued = workers.filter(worker => !worker.abandoned && worker.status === 'queued');
    if (!queued.length) return null;
    const now = this.now();
    const oldest = Math.min(...queued.map(worker => worker.createdAt));
    return Math.max(0, this.thresholdMs - (now - this.lastEventAt), this.thresholdMs - (now - oldest));
  }
}
