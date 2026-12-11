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

/** Runs `read` and hands its result to `apply` only when nothing newer landed while it was in flight: a later read of
 *  the same key, or a change in what `current` reports (a live snapshot event, a removal). So a slow refetch never
 *  rolls a panel back over a newer snapshot. A failed read is reported to `failed` and left to the next event. */
export function readLatest<K, S, R>(reads: Map<K, symbol>, key: K, current: () => S, read: () => Promise<R>, apply: (result: R) => void, failed: (cause: unknown) => void = () => undefined): Promise<void> {
  const before = current(), token = Symbol();
  reads.set(key, token);
  return read().then(result => { if (reads.get(key) === token && current() === before) apply(result); }, failed)
    .finally(() => { if (reads.get(key) === token) reads.delete(key); });
}
